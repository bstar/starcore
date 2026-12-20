//! Offscreen hardware rasterization. No window system or remote GPU is required.
use anyhow::{ensure, Context, Result};
use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};
use tiny_skia::{
    Color as SkColor, FillRule, Mask, Paint, Path, PathSegment, PixmapPaint, PixmapRef, Shader,
    Stroke, Transform,
};
use vello::{
    kurbo::{Affine, BezPath, Cap, Join, Rect},
    peniko::{Blob, Color, Fill, ImageAlphaType, ImageBrush, ImageData, ImageFormat, ImageQuality},
    wgpu, AaConfig, AaSupport, RenderParams, Renderer, RendererOptions, Scene,
};

const IMAGE_BYTES: usize = 128 * 1024 * 1024;
const IMAGE_COUNT: usize = 2048;
#[derive(Default)]
struct Images {
    images: HashMap<(u64, u32, u32, bool), ImageData>,
    bytes: usize,
}
impl Images {
    fn get(&mut self, bytes: &[u8], width: u32, height: u32, premultiplied: bool) -> ImageData {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hash);
        let key = (hash.finish(), width, height, premultiplied);
        if let Some(image) = self.images.get(&key) {
            if image.data.data() == bytes {
                return image.clone();
            }
        }
        if let Some(old) = self.images.remove(&key) {
            self.bytes = self.bytes.saturating_sub(old.data.data().len());
        }
        if self.bytes.saturating_add(bytes.len()) > IMAGE_BYTES || self.images.len() >= IMAGE_COUNT
        {
            self.images.clear();
            self.bytes = 0;
        }
        let image = ImageData {
            data: Blob::from(bytes.to_vec()),
            format: ImageFormat::Rgba8,
            alpha_type: if premultiplied {
                ImageAlphaType::AlphaPremultiplied
            } else {
                ImageAlphaType::Alpha
            },
            width,
            height,
        };
        self.bytes += bytes.len();
        self.images.insert(key, image.clone());
        image
    }
}
pub(super) struct Canvas {
    pub width: u32,
    pub height: u32,
    pub scene: Scene,
    images: Arc<Mutex<Images>>,
    error: Option<String>,
}
fn affine(t: Transform) -> Affine {
    Affine::new([
        t.sx as f64,
        t.ky as f64,
        t.kx as f64,
        t.sy as f64,
        t.tx as f64,
        t.ty as f64,
    ])
}
fn color(c: SkColor) -> Color {
    Color::from_rgba8(
        (c.red() * 255.).round() as u8,
        (c.green() * 255.).round() as u8,
        (c.blue() * 255.).round() as u8,
        (c.alpha() * 255.).round() as u8,
    )
}
fn path(p: &Path) -> BezPath {
    let mut b = BezPath::new();
    for s in p.segments() {
        match s {
            PathSegment::MoveTo(p) => b.move_to((p.x as f64, p.y as f64)),
            PathSegment::LineTo(p) => b.line_to((p.x as f64, p.y as f64)),
            PathSegment::QuadTo(a, p) => {
                b.quad_to((a.x as f64, a.y as f64), (p.x as f64, p.y as f64))
            }
            PathSegment::CubicTo(a, b0, p) => b.curve_to(
                (a.x as f64, a.y as f64),
                (b0.x as f64, b0.y as f64),
                (p.x as f64, p.y as f64),
            ),
            PathSegment::Close => b.close_path(),
        }
    }
    b
}
impl Canvas {
    fn validate(&self) -> Result<()> {
        if let Some(error) = &self.error {
            anyhow::bail!("{error}");
        }
        ensure!(
            (1..=8192).contains(&self.width)
                && (1..=8192).contains(&self.height)
                && u64::from(self.width) * u64::from(self.height) <= 32_000_000,
            "GPU frame exceeds bounds"
        );
        Ok(())
    }

    pub fn append_layer(&mut self, layer: Self, x: u16, y: u16) -> Result<()> {
        if let Some(error) = layer.error {
            anyhow::bail!("{error}");
        }
        let transform = Affine::translate((f64::from(x), f64::from(y)));
        self.scene.push_layer(
            Fill::NonZero,
            vello::peniko::Compose::SrcOver,
            1.,
            transform,
            &Rect::new(0., 0., f64::from(layer.width), f64::from(layer.height)),
        );
        self.scene.append(&layer.scene, Some(transform));
        self.scene.pop_layer();
        Ok(())
    }

    fn paint(&mut self, p: &Paint<'_>) -> Option<Color> {
        match p.shader {
            Shader::SolidColor(c) => Some(color(c)),
            _ => {
                self.error = Some("Unsupported GPU paint shader".into());
                None
            }
        }
    }
    fn mask(&mut self, mask: Option<&Mask>) -> bool {
        if mask.is_some() {
            self.error = Some("Unsupported arbitrary GPU raster mask".into());
            false
        } else {
            true
        }
    }
    pub fn fill_color(&mut self, c: SkColor) {
        self.scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            color(c),
            None,
            &Rect::new(0., 0., self.width as f64, self.height as f64),
        );
    }
    pub fn fill_rect(
        &mut self,
        r: tiny_skia::Rect,
        p: &Paint<'_>,
        t: Transform,
        m: Option<&Mask>,
    ) -> Option<()> {
        if !self.mask(m) {
            return None;
        }
        if p.blend_mode == tiny_skia::BlendMode::Clear {
            let rect = Rect::new(
                r.left() as f64,
                r.top() as f64,
                r.right() as f64,
                r.bottom() as f64,
            );
            self.scene.push_layer(
                Fill::NonZero,
                vello::peniko::Compose::DestOut,
                1.,
                affine(t),
                &rect,
            );
            self.scene
                .fill(Fill::NonZero, affine(t), Color::BLACK, None, &rect);
            self.scene.pop_layer();
            return Some(());
        }
        let c = self.paint(p)?;
        self.scene.fill(
            Fill::NonZero,
            affine(t),
            c,
            None,
            &Rect::new(
                r.left() as f64,
                r.top() as f64,
                r.right() as f64,
                r.bottom() as f64,
            ),
        );
        Some(())
    }
    pub fn fill_path(
        &mut self,
        p: &Path,
        paint: &Paint<'_>,
        r: FillRule,
        t: Transform,
        m: Option<&Mask>,
    ) -> Option<()> {
        if !self.mask(m) {
            return None;
        }
        let c = self.paint(paint)?;
        self.scene.fill(
            match r {
                FillRule::Winding => Fill::NonZero,
                FillRule::EvenOdd => Fill::EvenOdd,
            },
            affine(t),
            c,
            None,
            &path(p),
        );
        Some(())
    }
    pub fn stroke_path(
        &mut self,
        p: &Path,
        paint: &Paint<'_>,
        s: &Stroke,
        t: Transform,
        m: Option<&Mask>,
    ) -> Option<()> {
        if !self.mask(m) {
            return None;
        }
        let c = self.paint(paint)?;
        if s.dash.is_some() {
            self.error = Some("GPU stroke dashes are not supported".into());
            return None;
        }
        let cap = match s.line_cap {
            tiny_skia::LineCap::Butt => Cap::Butt,
            tiny_skia::LineCap::Round => Cap::Round,
            tiny_skia::LineCap::Square => Cap::Square,
        };
        let join = match s.line_join {
            tiny_skia::LineJoin::Round => Join::Round,
            tiny_skia::LineJoin::Bevel => Join::Bevel,
            _ => Join::Miter,
        };
        let style = vello::kurbo::Stroke::new(s.width as f64)
            .with_caps(cap)
            .with_join(join)
            .with_miter_limit(s.miter_limit as f64);
        self.scene.stroke(&style, affine(t), c, None, &path(p));
        Some(())
    }
    pub fn draw_pixmap(
        &mut self,
        x: i32,
        y: i32,
        p: PixmapRef<'_>,
        paint: &PixmapPaint,
        t: Transform,
        m: Option<&Mask>,
    ) {
        if !self.mask(m) {
            return;
        }
        if paint.blend_mode != tiny_skia::BlendMode::SourceOver {
            self.error = Some("Unsupported GPU image blend mode".into());
            return;
        }
        let image =
            self.images
                .lock()
                .expect("GPU image cache")
                .get(p.data(), p.width(), p.height(), true);
        let brush = ImageBrush::new(image)
            .with_alpha(paint.opacity)
            .with_quality(if paint.quality == tiny_skia::FilterQuality::Nearest {
                ImageQuality::Low
            } else {
                ImageQuality::Medium
            });
        self.scene
            .draw_image(&brush, affine(t) * Affine::translate((x as f64, y as f64)));
    }
    pub fn rgba(
        &mut self,
        image: &crate::image::RgbaImage,
        t: Transform,
        clip: [f32; 4],
        nearest: bool,
    ) {
        let data = self.images.lock().expect("GPU image cache").get(
            image.as_raw(),
            image.width(),
            image.height(),
            false,
        );
        let brush = ImageBrush::new(data).with_quality(if nearest {
            ImageQuality::Low
        } else {
            ImageQuality::Medium
        });
        let [x, y, w, h] = clip;
        self.scene.push_clip_layer(
            Fill::NonZero,
            Affine::IDENTITY,
            &Rect::new(x as f64, y as f64, (x + w) as f64, (y + h) as f64),
        );
        self.scene.draw_image(&brush, affine(t));
        self.scene.pop_layer();
    }
}
struct Target {
    texture: wgpu::Texture,
    readback: wgpu::Buffer,
    width: u32,
    height: u32,
    stride: u32,
}
impl Target {
    fn new(device: &wgpu::Device, texture: wgpu::Texture) -> Self {
        let (width, height) = (texture.width(), texture.height());
        let stride = (width * 4).div_ceil(256) * 256;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("STAR/CORE bounded readback"),
            size: u64::from(stride) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Self {
            texture,
            readback,
            width,
            height,
            stride,
        }
    }

    fn pixels(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Result<Vec<u8>> {
        let (width, height) = (self.width, self.height);
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.stride),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        let (tx, rx) = mpsc::sync_channel(1);
        self.readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_secs(10)),
            })
            .context("Wait for GPU readback")?;
        rx.recv_timeout(Duration::from_secs(10))
            .context("GPU readback timeout")??;
        let mapping = self.readback.slice(..).get_mapped_range()?;
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        for row in mapping.chunks_exact(self.stride as usize) {
            pixels.extend_from_slice(&row[..width as usize * 4]);
        }
        drop(mapping);
        self.readback.unmap();
        Ok(pixels)
    }
}
pub(super) struct Gpu {
    pub rasterizer: Rasterizer,
    target: Option<Target>,
    pub name: String,
    pub backend: String,
}
impl Gpu {
    pub fn new() -> Result<Self> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        }))
        .context("No hardware GPU adapter")?;
        let info = adapter.get_info();
        ensure!(
            !matches!(info.device_type, wgpu::DeviceType::Cpu),
            "Refusing software adapter {} as hardware acceleration",
            info.name
        );
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("STAR/CORE GPU"),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .context("Open GPU device")?;
        let rasterizer = Rasterizer::new(device, queue)?;
        tracing::info!(adapter=%info.name,backend=?info.backend,"Hardware scene rasterizer ready");
        Ok(Self {
            rasterizer,
            target: None,
            name: info.name,
            backend: format!("{:?}", info.backend),
        })
    }
    pub fn render(&mut self, canvas: Canvas) -> Result<Vec<u8>> {
        canvas.validate()?;
        let (width, height) = (canvas.width, canvas.height);
        if self
            .target
            .as_ref()
            .is_none_or(|t| t.width != width || t.height != height)
        {
            let texture = self.rasterizer.texture(
                "STAR/CORE RGBA scene",
                width,
                height,
                wgpu::TextureUsages::COPY_SRC,
            );
            self.target = Some(Target::new(&self.rasterizer.device, texture));
        }
        let target = self.target.as_ref().unwrap();
        let view = target.texture.create_view(&Default::default());
        self.rasterizer.render(canvas, &view)?;
        target.pixels(&self.rasterizer.device, &self.rasterizer.queue)
    }
}

pub(super) struct Rasterizer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
    images: Arc<Mutex<Images>>,
}

impl Rasterizer {
    fn new(device: wgpu::Device, queue: wgpu::Queue) -> Result<Self> {
        let renderer = Renderer::new(
            &device,
            RendererOptions {
                use_cpu: false,
                antialiasing_support: AaSupport::area_only(),
                num_init_threads: std::num::NonZeroUsize::new(1),
                pipeline_cache: None,
            },
        )
        .context("Initialize Vello compute renderer")?;
        Ok(Self {
            device,
            queue,
            renderer,
            images: Arc::new(Mutex::new(Images::default())),
        })
    }

    pub fn canvas(&self, width: u32, height: u32) -> Canvas {
        // Vello 0.11's solid-only resolver returns an empty image atlas, which
        // replaces its persistent atlas with a 1x1 texture without invalidating
        // cached image residency. A live-canvas foreground pass often has no
        // artwork: the next frame would reuse atlas coordinates whose text
        // pixels have been discarded. Keep the image resolver active even for
        // empty/vector-only passes with an invisible, cached 1x1 image.
        let sentinel = self
            .images
            .lock()
            .expect("GPU image cache")
            .get(&[0; 4], 1, 1, true);
        let mut scene = Scene::new();
        scene.draw_image(&sentinel, Affine::IDENTITY);
        Canvas {
            width,
            height,
            scene,
            images: self.images.clone(),
            error: None,
        }
    }

    fn texture(
        &self,
        label: &str,
        width: u32,
        height: u32,
        usage: wgpu::TextureUsages,
    ) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING | usage,
            view_formats: &[],
        })
    }

    fn render(&mut self, canvas: Canvas, view: &wgpu::TextureView) -> Result<()> {
        self.renderer
            .render_to_texture(
                &self.device,
                &self.queue,
                &canvas.scene,
                view,
                &RenderParams {
                    base_color: Color::TRANSPARENT,
                    width: canvas.width,
                    height: canvas.height,
                    antialiasing_method: AaConfig::Area,
                },
            )
            .context("GPU scene rasterization")
    }
}

/// Renders native scenes to textures on an application's own GPU device.
pub struct TextureRenderer {
    painter: super::native::Painter,
    rasterizer: Rasterizer,
    premultiply: wgpu::ComputePipeline,
    scratch: Option<wgpu::Texture>,
}

impl TextureRenderer {
    /// The device and queue must be a matched pair from wgpu 30. Use a
    /// compute-capable adapter. Standard `wgpu::Limits::default()` suffice
    /// with no optional device features.
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> Result<Self> {
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("STAR/CORE premultiply scene"),
            source: wgpu::ShaderSource::Wgsl(
                r#"
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var output: texture_storage_2d<rgba8unorm, write>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3u) {
    if any(id.xy >= textureDimensions(output)) {
        return;
    }
    let pixel = textureLoad(source, vec2i(id.xy), 0);
    textureStore(output, vec2i(id.xy), vec4f(pixel.rgb * pixel.a, pixel.a));
}
"#
                .into(),
            ),
        });
        let premultiply = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("STAR/CORE premultiply scene"),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let rasterizer = Rasterizer::new(device, queue);
        if let Some(error) = pollster::block_on(validation.pop()) {
            return Err(error).context("Initialize STAR/CORE scene texture pipelines");
        }
        Ok(Self {
            painter: super::native::Painter::with_font(super::font::Font::default().configured()),
            rasterizer: rasterizer?,
            premultiply,
            scratch: None,
        })
    }

    /// Submits rendering and returns a new sampleable `Rgba8Unorm` texture
    /// with premultiplied alpha. Subsequent submissions on the same queue can
    /// sample it directly. Later renders leave earlier textures intact.
    pub fn render(&mut self, scene: &super::protocol::Scene) -> Result<wgpu::Texture> {
        let viewport = scene.viewport.validate()?;
        let max_dimension = self.rasterizer.device.limits().max_texture_dimension_2d;
        ensure!(
            viewport.width <= max_dimension && viewport.height <= max_dimension,
            "Scene viewport exceeds the GPU device texture limit"
        );
        let canvas = self.painter.texture_canvas(scene, &self.rasterizer)?;
        canvas.validate()?;
        let validation = self
            .rasterizer
            .device
            .push_error_scope(wgpu::ErrorFilter::Validation);
        let result = self.render_canvas(canvas);
        if let Some(error) = pollster::block_on(validation.pop()) {
            // A failed GPU command can leave the Vello atlas or scratch texture invalid.
            self.scratch = None;
            self.rasterizer = Rasterizer::new(
                self.rasterizer.device.clone(),
                self.rasterizer.queue.clone(),
            )?;
            return Err(error).context("Render STAR/CORE scene texture");
        }
        result
    }

    fn render_canvas(&mut self, canvas: Canvas) -> Result<wgpu::Texture> {
        let (width, height) = (canvas.width, canvas.height);
        let usage = wgpu::TextureUsages::TEXTURE_BINDING;
        if self
            .scratch
            .as_ref()
            .is_none_or(|texture| texture.width() != width || texture.height() != height)
        {
            self.scratch =
                Some(
                    self.rasterizer
                        .texture("STAR/CORE Vello target", width, height, usage),
                );
        }
        let source = self
            .scratch
            .as_ref()
            .unwrap()
            .create_view(&Default::default());
        // Vello 0.11 writes straight alpha. Premultiply on the GPU for consumers
        // using premultiplied source-over blending.
        self.rasterizer.render(canvas, &source)?;
        let output = self.rasterizer.texture(
            "STAR/CORE scene texture",
            width,
            height,
            usage | wgpu::TextureUsages::COPY_SRC,
        );
        let view = output.create_view(&Default::default());
        let bind_group = self
            .rasterizer
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("STAR/CORE scene textures"),
                layout: &self.premultiply.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                ],
            });
        let mut encoder = self
            .rasterizer
            .device
            .create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.premultiply);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
        }
        self.rasterizer.queue.submit([encoder.finish()]);
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        image::{Rgba, RgbaImage},
        native_surface::PixelRect,
        ratatui::{buffer::Buffer, layout},
        terminal_graphics::{
            assets::encode_png,
            placement::Placement,
            protocol::{Component, ImageScale, Rect, Scene, Viewport},
        },
    };

    #[test]
    #[ignore = "requires a compute-capable wgpu adapter"]
    fn texture_frames_keep_pixels_and_premultiply_placed_images() -> Result<()> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_limits: wgpu::Limits::default(),
                ..Default::default()
            }))?;
        let mut renderer = crate::terminal_graphics::renderer::TextureRenderer::new(
            device.clone(),
            queue.clone(),
        )?;
        let viewport = Viewport {
            columns: 2,
            rows: 1,
            width: 39,
            height: 21,
            generation: 1,
        };
        let mut scene =
            Scene::from_buffer(&Buffer::empty(layout::Rect::new(0, 0, 2, 1)), viewport, 1);
        scene.spans.clear();
        scene.background = "transparent".into();
        let cell = Rect {
            x: 1,
            y: 0,
            width: 1,
            height: 1,
        };
        scene.components.push(Component::Image {
            rect: cell,
            id: "preview".into(),
            png: Some(encode_png(&RgbaImage::from_pixel(
                1,
                1,
                Rgba([240, 160, 80, 128]),
            ))?),
            scale: ImageScale::Smooth,
            zoom: 100,
        });
        scene
            .placements
            .push(Placement::new(cell, PixelRect::new(7, 2, 19, 17)));
        let first = renderer.render(&scene)?;
        assert_eq!(first.format(), wgpu::TextureFormat::Rgba8Unorm);
        assert!(first.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING));

        scene.background = "#224466".into();
        scene.components.clear();
        scene.placements.clear();
        let second = renderer.render(&scene)?;
        scene.viewport.height = 0;
        assert!(renderer.render(&scene).is_err());
        scene.viewport.height = 7;
        let resized = renderer.render(&scene)?;
        assert_eq!((resized.width(), resized.height()), (39, 7));

        // Readback happens only here, after subsequent frames were submitted.
        let pixels = |texture| -> Result<RgbaImage> {
            let target = Target::new(&device, texture);
            let bytes = target.pixels(&device, &queue)?;
            RgbaImage::from_raw(target.width, target.height, bytes).context("Texture pixels")
        };
        let first = pixels(first)?;
        assert_eq!(first.dimensions(), (39, 21));
        assert_eq!(first.get_pixel(0, 0).0, [0; 4]);
        assert_eq!(first.get_pixel(34, 10).0, [0; 4]);
        for (actual, expected) in first
            .get_pixel(16, 10)
            .0
            .into_iter()
            .zip([120, 80, 40, 128])
        {
            assert!(actual.abs_diff(expected) <= 1, "{actual} vs {expected}");
        }
        assert_eq!(pixels(second)?.get_pixel(38, 20).0, [34, 68, 102, 255]);
        Ok(())
    }
}
