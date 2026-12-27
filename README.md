# ColorTune

Per-display brightness, contrast and gamma for Windows, with profiles.

ColorTune adjusts colours through the Windows gamma ramp, for all channels together or for red, green and blue separately. It has a window and a command line in one exe.

## Install

Download `colortune.exe` from the [latest release](https://github.com/Luner-0/colortune/releases/latest) and run it. There is no installer.

To build it yourself, install [Rust](https://rustup.rs) and run:

```powershell
cargo build --release
```

The exe is written to `target\release\colortune.exe`.

## Using the window

1. Select a display.
2. Pick a colour channel and move the sliders. Changes apply immediately.
3. To keep the settings, type a profile name and click **Save current**. A profile holds all three channels and can be applied to any display.

**Restore Defaults** puts the selected display back to normal.

**Keep applied** (on by default) checks every second and puts your settings back if something, such as a fullscreen game, resets them. It only works while ColorTune is open; minimised is fine.

When ColorTune opens, the sliders start at the display's current colours. If another program or a calibration profile set colours the sliders can't match, the window says so, and moving a slider replaces them.

## Command line

```text
colortune            (opens the window)
colortune list
colortune set <display> [--channel all|red|green|blue] [--brightness 0-100] [--contrast 0-100] [--gamma 0.30-2.80]
colortune reset <display>
colortune primary <display>
colortune apply <profile> <display>
```

`<display>` is the number shown by `colortune list`. For example:

```powershell
.\colortune.exe set 1 --brightness 55 --gamma 1.2
.\colortune.exe apply "Night mode" 1
```

- The defaults are brightness 50, contrast 50 and gamma 1.00. `set` uses them for any option you leave out, rather than keeping the current value.
- With `--channel`, the other channels are left as they are.
- `primary` makes that display the main one.
- Profiles are created in the window, and their names are case-sensitive here.
- Commands apply once. **Keep applied** is only available in the window.

## The Windows limit

Windows rejects colours that are too far from normal. The sliders stop at that point and show the allowed range.

**Remove limit (admin)** lifts it by setting the registry value `GdiIcmGammaRange` to 256 under `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ICM`. It asks for admin permission and may need a restart. With the limit off, any app can push your screen to extremes, even fully black. **Restore limit** removes the value again.

## Profiles file

Profiles are stored in `%APPDATA%\ColorTune\profiles.txt`, one per line: the name, a tab, then brightness, contrast and gamma for red, green and blue, separated by spaces.

## Tests

```powershell
cargo test
```
