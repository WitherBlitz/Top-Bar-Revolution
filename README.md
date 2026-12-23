# Top Bar Revolution

![The bar, its editor and the clock panel](docs/preview.png)

A bar at the top of your Windows screen that shows how your PCs are doing. Written in Rust and drawn
with Vulkan, exactly once a second: the moment the clock's seconds change.

It is a from-scratch rewrite of a fork of **[TopBar](https://github.com/Rikonardo/TopBar) by
[Rikonardo](https://github.com/Rikonardo)**, whose look and idea it keeps. The bar before the rewrite
is on the [`legacy-topbar`](../../tree/legacy-topbar) branch.

## What's on it

- **CPU** (a bar per core), **RAM**, every **GPU** (load or VRAM), the **clock**, **apps** to start,
  **text**, and **text read from a file**.
- **Click a reading** to see the programs using the most of it. **Click the clock** for a calendar,
  stopwatch, timer and alarm.
- **Your other PCs**: bars on the same network find each other and show each other's CPU, RAM and GPUs.
  One that is off turns into a button that wakes it (Wake-on-LAN).
- Nine looks, your own colours, four sizes, any installed font.
- Room is kept for it at the top of the main screen, it steps aside for full-screen games and videos,
  and it keeps its place through monitor changes, sleep and Explorer restarts.

## Putting widgets on it

Right-click the bar and choose **Edit the bar…**

- Everything it can show is there as it will look, live. **Click it to put it on the bar, click it again
  to take it off.**
- On the bar itself: **drag** a widget to move it, drag it **down off the bar** to remove it, **click** it
  for its options. Ctrl+Z undoes.
- **Presets** keep whole setups. Settings of the older Top Bar are found and brought over by themselves,
  also as a preset called *My setup*.

![The looks](docs/looks.png)

## What it costs

Measured next to the older bar, at the same time, on the same PC, with the same widgets:

| | Older bar | This one |
| --- | --- | --- |
| CPU time | 53 ms a second | 3.6 ms a second |
| Memory (working set) | 157 MB | 7 MB |
| GPU | 0.08 % | 0.07 % |
| Frames | | 1 a second, 14 to 35 ms after it begins |

It draws on the integrated GPU if there is one, else on the card with the least memory, and sleeps in
between.

## Settings

They are in one file, `%APPDATA%\Top Bar Revolution\config.json`. Every PC has its own bar in it and the
presets are shared, so the same file can be on all your PCs. Changes made to it by hand show at once.

Started from the Vapour app store, the file is kept in Vapour Cloud: it goes up when you press *Done*.
Vapour uploads once each time it starts an app, so later changes go up at its next start, or right away
with *Save now*.

## Build

Needs Windows 10 or 11, [Rust](https://rustup.rs) and a graphics driver with Vulkan.

```bat
cargo build --release
```

That makes `target\release\TopBar.exe`, which is all there is. The shaders are compiled already; after
changing one, `glslc shaders/quad.vert -o shaders/quad.vert.spv` (and the same for `quad.frag`) from the
Vulkan SDK does it again.

| File | What's in it |
| --- | --- |
| `src/app.rs` | The window, the second's tick, mouse and keys |
| `src/bar.rs` | Laying out and drawing the bar |
| `src/edit.rs`, `src/panel.rs`, `src/ui.rs` | The editor, the panels, and the controls in them |
| `src/gfx.rs`, `src/text.rs`, `shaders/` | Vulkan, and the sheet of letters and icons |
| `src/stats.rs`, `src/lan.rs` | This PC's readings, and the other PCs' |
| `src/conf.rs`, `src/cloud.rs` | Settings, looks, presets, bringing over old ones; Vapour Cloud |
| `src/win.rs` | Everything asked of Windows |

`TopBar.exe --shot bar picture.bmp` draws one picture without opening a window (also `edit`, `look`,
`presets`, `pcs`, `clock`, `cpu`, `ram`, `gpu`, `menu`).

## License

[GPL-3.0](LICENSE), like TopBar. The bundled JetBrains Mono font is under the
[SIL Open Font License](assets/OFL.txt).
