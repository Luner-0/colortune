# ColorTune

Per-display brightness, contrast and gamma for Windows, with profiles.

ColorTune adjusts colours through the Windows gamma ramp, for all channels together or for red, green and blue separately. It has a window and a command line in one exe.

![The ColorTune window with two displays, two profiles and a game](docs/screenshot.png)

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

If you delete a profile or save over one by mistake, click **Undo** in the list. It works until you change another profile or close ColorTune.

**Keep applied** (on by default) checks every second and puts your settings back if something, such as a fullscreen game, resets them. It only works while ColorTune is open; minimised is fine. If you close and reopen ColorTune, it carries on as long as the display still shows the colours it last applied.

When ColorTune opens, the sliders start at the display's current colours. If another program or a calibration profile set colours the sliders can't match, the window says so, and moving a slider replaces them. Until all three channels are replaced, those colours can't be saved as a profile.

Opening ColorTune a second time brings the open window forward.

### Hotkeys

Click **Set hotkey** next to a profile and press the keys: a function key, or two of Ctrl, Alt and Shift with another key. The hotkey then applies the profile from anywhere, even in a game. With several displays, you can choose which ones it changes.

### Games

Under **Games**, type the name of a game's exe or pick it from **Running apps**, choose a profile and click **Add**. The profile is applied while the game runs, even if **Keep applied** is off. When the game or ColorTune closes, the display goes back to the colours it had before, unless you changed them in the meantime. If several games are running, the one started last counts.

ColorTune only looks at the names of running programs. It doesn't open or change the game.

Hotkeys and games work while ColorTune is open; minimised is fine.

## Command line

```text
colortune            (opens the window)
colortune list
colortune set <display> [--channel all|red|green|blue] [--brightness 0-100] [--contrast 0-100] [--gamma 0.30-2.80]
colortune reset <display>
colortune primary <display>
colortune apply <profile> <display>
colortune licences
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
- Commands apply once. **Keep applied** is only available in the window, but an open window picks up what a command applied and keeps that.

## The Windows limit

Windows rejects colours that are too far from normal. The sliders stop at that point and show the allowed range.

**Remove limit (admin)** lifts it by setting the registry value `GdiIcmGammaRange` to 256 under `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ICM`. It asks for admin permission and may need a restart. With the limit off, any app can push your screen to extremes, even fully black. **Restore limit** removes the value again.

## Profiles file

Profiles are stored in `%APPDATA%\ColorTune\profiles.txt`, one per line: the name, a tab, then brightness, contrast and gamma for red, green and blue, separated by spaces.

If part of the file can't be read, ColorTune says so and copies the original to `profiles.backup1.txt` (then `2`, and so on) in the same folder before saving over it.

`settings.txt` in that folder holds your hotkeys, games and the **Keep applied** switch.

`applied.txt` in that folder records what ColorTune last applied to each display. It's safe to delete.

## Tests

```powershell
cargo test
```

## Licence

ColorTune is free to use, change and share under the [MIT licence](LICENSE).

[THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt) lists the libraries and fonts in the exe with their licence texts. The exe contains it too: click **Licences** at the bottom of the window, or run `colortune licences`.

After changing dependencies, run `python tools/licenses.py` to update it. It stops if a licence is missing or not on its list of permissive ones.

## Releasing

Set the new version in `Cargo.toml`, run `cargo build` so `Cargo.lock` follows, and push both to `main`. Then push a tag for that version, with the release notes as its message:

```powershell
git tag -a v1.2.3 -m "New: what changed."
git push origin v1.2.3
```

GitHub Actions tests and builds the exe on Windows and publishes the release. If the tag doesn't match `Cargo.toml` or a test fails, nothing is published.
