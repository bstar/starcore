# Playtronics application theme · 1.0

This is the visual contract for STAR apps offering Playtronics. It applies to native windows, embedded panels, remote presentations and terminal cells. It defines a target. An app passes only after the checks below. Other themes keep their own visual rules.

The reference is the **performance module in the STAR/WM top bar**, implemented in `desk/src/monitor.rs` and `desk/src/palette.rs`. Its CPU, RAM, GPU, download and upload groups read as one instrument. The labels carry the color. The numbers stay bright, aligned and easy to compare. Apply that distinction to file information, session activity and transport controls.

## Color roles

[colors.toml](colors.toml) is the system palette for Midnight, the reference accent. The table below defines chrome roles independently of terminal ANSI slots. Hex values are opaque sRGB.

| Role | Value | Use |
| --- | --- | --- |
| Ground | #16181A | File list, terminal, preview well |
| Panel | #1E2124 | Header, toolbar, inspector, footer |
| Raised | #272B2F | Selected or hovered control and selected row |
| Hairline | #3A4046 | One divider per boundary |
| Primary | #E6E8EA | Values, names, body copy |
| Secondary | #9AA3AB | Metadata, units, inactive labels |
| Focus | #84D6FF | Current workspace accent by default in Midnight |
| Lavender | #B9A0FF | RAM, alternate mode, tab marker |
| Mint | #63D9B0 | GPU, ready, success |
| Blue | #72BFFF | Download, read, incoming |
| Rose | #FF93AC | Upload, write, outgoing |
| Amber | #FFC16C | Attention, pending decision |
| Coral | #FF8585 | Critical temperature or failure, paired with text or a symbol |
| Teal | #83DCD5 | Cool temperature |

- A palette change may replace focus ink and secondary cues. Keep the ground, panels, dividers and wallpaper stable. No tinted haze, glow, large colored fills or accent gradients.
- Use a short colored label or glyph and a neutral value. Keep semantic colors distinct from the workspace accent. An outgoing arrow must remain distinguishable from an error by shape and wording.
- For secondary action icons, STAR/WM mixes 80% mint #A3EBCF, lilac #D0BCFF or peach #FFC399 with 20% workspace accent, flooring each sRGB channel. The five performance labels keep their fixed roles above.
- Aim for 4.5:1 text contrast on each actual surface. Lift dark accents locally as needed. Use ground ink on a solid light focus badge. Never communicate state through hue alone.

## Geometry and behavior

Use logical pixels at 1×. Scale the whole layout once. Snap shared edges together. A pointer target and its painted control come from the same rectangle.

| Element | Native treatment | Cells treatment |
| --- | --- | --- |
| Compact metric | 68 px slot, 10 px medium mono label, 12 px right-aligned value | Fixed display columns, right-aligned value |
| Divider | 1 × 14 px centered in the group | One space or a single vertical rule |
| Temperature | 38 × 18 px, 5 px radius, 11 px ink over 12.5% tint | Compact value with degree unit |
| Toolbar | 32 px control, 6 px radius, 10–14 px horizontal inset, 6–8 px gap | One row, a space on each side when available |
| Application footer | 40 px including the top rule and any bottom inset. Center controls vertically. Use `Node::footer()` in CORE layouts. | One row |
| List | 13 px text, 24–32 px rows, 12–16 px outer inset | One row per item with a visible cursor |
| Focus | Accent edge or marker plus label or shape | Marker or reverse video plus text |

1. Group related controls on one track. Keep navigation, file actions and view selection visually separate. Scope per-pane actions to their pane. Never draw two borders at a shared seam.
2. Align related values on a common baseline with tabular digits. Align arrow centers optically to the digits. Hide optional units, temperatures or secondary columns before clipping commands. Expose omitted information in details. Keep graphs out of the compact bar.
3. Hover brightens lines or raises the local face only. Keyboard focus, selected items, pressed controls and disabled actions must remain distinguishable. A mode switch must show the current choice. Re-selecting it is idempotent.
4. Preserve state across presentation changes. Support keyboard access and the same primary actions in cells. Use display width for Unicode. Respect terminal palette limits and provide textual fallbacks. Keep the user's terminal ANSI colors distinct from chrome roles.
5. Preserve media aspect ratio. Embedded previews may center-crop with rounded clipping. Fullscreen must offer the complete frame. Reserve space only for visible controls and details. A transient size fallback must restore the preferred layout when space returns.
6. Follow the declared system theme while System is selected. Prefer explicit app choices. Resolve workspace accent overrides before the global palette. If unavailable, use the system accent. No subprocesses, synchronous compositor calls or per-frame filesystem reads in paint code.

## Acceptance checks

- Compare a native capture at 1× and 2× with the top bar. Check neutral surfaces, item baselines, inactive and active panes, hover, keyboard focus and a long Unicode label.
- Exercise a narrow viewport, a large viewport and the transition back. Verify selection, scroll, focus, menu hit targets and drag destinations.
- Test cells at 80×24 and 140×48, with and without true color. At the minimum size, allow a compact layout or a clear size hint. Every action remains reachable after resizing.
- Change the accent while a task is running. Check that the background stays fixed, ANSI colors retain their meanings and the task continues without reconnecting. Test System and an explicit non-Playtronics theme.
- Record renderer, dimensions, screenshots or fixture results, and any exceptions in the app's change review. Passing palette tests alone does not establish full conformance.
