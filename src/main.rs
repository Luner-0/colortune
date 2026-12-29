// Desktop colour settings: brightness / contrast / gamma per display and channel,
// applied through the Windows gamma ramp (same mechanism the control panel uses).
#![windows_subsystem = "windows"] // no console window; the CLI re-attaches to the terminal it was started from
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Button, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Layout, Margin, Rect,
    RichText, Sense, Slider, Stroke, StrokeKind, Ui,
};
use std::{collections::HashMap, env, process::exit, ptr::{null, null_mut}, sync::{Arc, Mutex}, time::Duration};

mod auto;
mod icon;
mod win;
use auto::*;
use win::*;

const LICENCES: &str = include_str!("../THIRD-PARTY-LICENSES.txt");

const HKLM: isize = 0x8000_0002u32 as i32 as isize;

const USAGE: &str = "usage:
  colortune            (opens the window)
  colortune list
  colortune set <display> [--channel all|red|green|blue] [--brightness 0-100] [--contrast 0-100] [--gamma 0.30-2.80]
  colortune reset <display>
  colortune primary <display>           (makes it the main display)
  colortune apply <profile> <display>   (profiles are saved from the window)
  colortune licences                    (of the software ColorTune includes)
defaults: brightness 50, contrast 50, gamma 1.00";

/// `id` is the monitor's own interface path, so it still matches after a replug; `dev.name` (\\.\DISPLAY1) may not.
#[derive(Clone)]
struct Monitor { dev: DisplayDevice, id: String, brand: String, model: String, primary: bool }

impl PartialEq for Monitor {
    fn eq(&self, o: &Self) -> bool { self.id == o.id && self.dev.name == o.dev.name && self.primary == o.primary }
}

fn device(parent: *const u16, i: u32, flags: u32) -> Option<DisplayDevice> {
    let mut dd: DisplayDevice = unsafe { std::mem::zeroed() };
    dd.cb = std::mem::size_of::<DisplayDevice>() as u32;
    (unsafe { EnumDisplayDevicesW(parent, i, &mut dd, flags) } != 0).then_some(dd)
}

fn wstr(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())])
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// EDID bytes for a monitor interface path like `\\?\DISPLAY#AOC2704#5&1a2b&0&UID4352#{...}`.
fn read_edid(interface: &str) -> Option<Vec<u8>> {
    let p: Vec<&str> = interface.trim_start_matches(r"\\?\").split('#').collect();
    if p.len() < 3 { return None }
    let key = wide(&format!(r"SYSTEM\CurrentControlSet\Enum\{}\{}\{}\Device Parameters", p[0], p[1], p[2]));
    let (mut buf, mut len) = (vec![0u8; 1024], 1024u32);
    let r = unsafe { RegGetValueW(HKLM, key.as_ptr(), wide("EDID").as_ptr(), 0x8, null_mut(), buf.as_mut_ptr(), &mut len) };
    (r == 0).then(|| { buf.truncate(len as usize); buf })
}

/// (brand, model) from EDID: 3-letter PNP maker ID + the 0xFC monitor-name descriptor.
fn parse_edid(e: &[u8]) -> Option<(String, String)> {
    if e.len() < 128 { return None }
    let m = u16::from_be_bytes([e[8], e[9]]);
    let pnp: String = [10, 5, 0].iter().map(|s| (b'A' - 1 + ((m >> s) & 31) as u8) as char).collect();
    let model = (54..126).step_by(18)
        .find(|&o| e[o..o + 3] == [0, 0, 0] && e[o + 3] == 0xFC)
        .map(|o| String::from_utf8_lossy(&e[o + 5..o + 18]).split('\n').next().unwrap_or("").trim().to_string())
        .unwrap_or_default();
    Some((brand(&pnp).to_string(), model))
}

// ponytail: common makers only, unknown ones show their 3-letter PNP code
fn brand(pnp: &str) -> &str {
    match pnp {
        "ACI" | "AUS" => "ASUS", "SAM" | "SEC" => "Samsung", "GSM" => "LG", "DEL" => "Dell", "ACR" => "Acer",
        "BNQ" => "BenQ", "HWP" | "HPN" => "HP", "LEN" => "Lenovo", "VSC" => "ViewSonic", "GBT" => "Gigabyte",
        "PHL" => "Philips", "SNY" => "Sony", "IVM" => "iiyama", "ENC" => "EIZO", "MSI" | "MSF" => "MSI",
        x => x,
    }
}

/// Displays attached to the desktop, named from their EDID.
fn displays() -> Vec<Monitor> {
    (0u32..)
        .map_while(|i| device(null(), i, 0))
        .filter(|d| d.flags & 1 != 0) // DISPLAY_DEVICE_ATTACHED_TO_DESKTOP
        .map(|dev| {
            let id = device(dev.name.as_ptr(), 0, 1).map(|m| wstr(&m.id)).unwrap_or_default(); // EDD_GET_DEVICE_INTERFACE_NAME
            let (brand, model) = read_edid(&id).and_then(|e| parse_edid(&e)).unwrap_or_else(|| (String::new(), "Unknown monitor".into()));
            let id = if id.is_empty() { wstr(&dev.name) } else { id };
            Monitor { id, brand, model, primary: dev.flags & 4 != 0, dev } // DISPLAY_DEVICE_PRIMARY_DEVICE
        })
        .collect()
}

/// Windows calls whichever display sits at (0, 0) the main one, so shift the whole layout to put `target` there.
fn layout_with_primary(at: &[(i32, i32)], target: usize) -> Vec<(i32, i32)> {
    let (ox, oy) = at[target];
    at.iter().map(|&(x, y)| (x - ox, y - oy)).collect()
}

fn set_primary(target: &DisplayDevice) -> Result<(), String> {
    const FAILED: &str = "Windows couldn't change the main display.";
    let mut modes: Vec<(DisplayDevice, DevMode)> = Vec::new();
    for m in displays() {
        let mut dm: DevMode = unsafe { std::mem::zeroed() };
        dm.size = std::mem::size_of::<DevMode>() as u16;
        // u32::MAX = ENUM_CURRENT_SETTINGS
        if unsafe { EnumDisplaySettingsExW(m.dev.name.as_ptr(), u32::MAX, &mut dm, 0) } == 0 { return Err(FAILED.into()) }
        dm.fields = 0x20; // DM_POSITION: leave resolution and refresh rate alone
        modes.push((m.dev, dm));
    }
    let t = modes.iter().position(|(d, _)| d.name == target.name).ok_or("That display isn't connected any more.")?;
    let old: Vec<_> = modes.iter().map(|(_, m)| (m.x, m.y)).collect();
    let new = layout_with_primary(&old, t);

    // Stage every display first (CDS_UPDATEREGISTRY | CDS_NORESET), then switch them all at once.
    let mut arrange = |at: &[(i32, i32)]| {
        for ((d, dm), &(x, y)) in modes.iter_mut().zip(at) {
            (dm.x, dm.y) = (x, y);
            let primary = if (x, y) == (0, 0) { 0x10 } else { 0 }; // CDS_SET_PRIMARY
            if unsafe { ChangeDisplaySettingsExW(d.name.as_ptr(), dm, 0, 0x1000_0001 | primary, null()) } != 0 { return false }
        }
        unsafe { ChangeDisplaySettingsExW(null(), null(), 0, 0, null()) == 0 }
    };
    if arrange(&new) { return Ok(()) }
    arrange(&old); // don't leave a half-staged layout for the next restart
    Err(FAILED.into())
}

/// One channel's ramp. 50/50/1.0 is identity.
// ponytail: linear contrast/brightness model, tweak the /50 and /100 scales if it should match NVIDIA's curve more closely
fn curve(brightness: f64, contrast: f64, gamma: f64) -> [u16; 256] {
    std::array::from_fn(|i| {
        let v = (i as f64 / 255.0).powf(1.0 / gamma);
        let v = (v - 0.5) * (contrast / 50.0) + 0.5 + (brightness - 50.0) / 100.0;
        (v.clamp(0.0, 1.0) * 65535.0).round() as u16
    })
}

fn fail(msg: &str) -> ! {
    eprintln!("{msg}");
    exit(1)
}

/// Slider values that produce this curve, if any do. Lets the window start from what's really on screen.
fn fit(have: &[u16; 256]) -> Option<[f64; 3]> {
    let close = |v: [f64; 3]| !curve_differs(have, &curve(v[0], v[1], v[2]));
    if close(DEFAULT) { return Some(DEFAULT) }
    // Clipped entries say nothing about the slope, so only use the ones in between (some drivers keep just the top byte).
    let pts: Vec<(f64, f64)> = have.iter().enumerate().filter(|(_, &y)| (0x100..0xFF00).contains(&y)).map(|(i, &y)| (i as f64 / 255.0, y as f64 / 65535.0)).collect();
    if pts.len() < 2 { return None }
    let n = pts.len() as f64;
    // Whole percentages first (all the window can set), then tenths (the command line can).
    [1.0, 10.0].into_iter().find_map(|scale| {
        (30..=280).filter_map(|g| {
            // For a given gamma the curve is a straight line in x^(1/gamma): least squares gives contrast and brightness.
            let gamma = g as f64 / 100.0;
            let xs: Vec<f64> = pts.iter().map(|p| p.0.powf(1.0 / gamma)).collect();
            let (mx, my) = (xs.iter().sum::<f64>() / n, pts.iter().map(|p| p.1).sum::<f64>() / n);
            let var: f64 = xs.iter().map(|x| (x - mx).powi(2)).sum();
            let slope = xs.iter().zip(&pts).map(|(x, p)| (x - mx) * (p.1 - my)).sum::<f64>() / var;
            let round = |x: f64| (x * scale).round() / scale;
            let v = [round((my - (mx - 0.5) * slope) * 100.0), round(slope * 50.0), gamma];
            if !(0.0..=100.0).contains(&v[0]) || !(0.0..=100.0).contains(&v[1]) || !close(v) { return None }
            let off: u64 = curve(v[0], v[1], v[2]).iter().zip(have).map(|(a, b)| a.abs_diff(*b) as u64).sum();
            Some((off, v))
        }).min_by_key(|(off, _)| *off).map(|(_, v)| v)
    })
}

/// Replace the given channels' curves in ONE read-modify-write. Separate back-to-back writes
/// per channel don't stick: the next read can return the old ramp and undo the previous channel.
fn apply_curves(display: &DisplayDevice, curves: &[(usize, [u16; 256])]) -> Result<(), String> {
    let mut ramp: Ramp = [[0; 256]; 3];
    if curves.len() < 3 {
        // The other channels must keep what they have; without knowing it, writing would black them out.
        ramp = current_ramp(display).ok_or("Couldn't read this display's current colours, so nothing was changed.")?;
    }
    for &(ch, c) in curves { ramp[ch] = c }
    unsafe {
        let dc = CreateDCW(display.name.as_ptr(), display.name.as_ptr(), null(), null());
        if dc == 0 { return Err("Couldn't open this display.".into()) }
        let ok = SetDeviceGammaRamp(dc, &ramp);
        DeleteDC(dc);
        if ok == 0 {
            return Err("Windows blocked these settings because they're too far from normal colours. Try milder values, or remove the Windows limit.".into());
        }
    }
    Ok(())
}

fn apply(display: &DisplayDevice, channels: &[usize], v: &Settings) -> Result<(), String> {
    apply_curves(display, &channels.iter().map(|&ch| (ch, curve(v[ch][0], v[ch][1], v[ch][2]))).collect::<Vec<_>>())
}

const DEFAULT: [f64; 3] = [50.0, 50.0, 1.0]; // brightness, contrast, gamma
const CHANNELS: [&str; 4] = ["All", "Red", "Green", "Blue"];

type Settings = [[f64; 3]; 3]; // [r/g/b] = brightness, contrast, gamma
type Profile = (String, Settings);

fn profiles_path() -> std::path::PathBuf {
    std::path::PathBuf::from(env::var_os("APPDATA").unwrap_or_default()).join("ColorTune").join("profiles.txt")
}

/// One profile per line: `name<TAB>9 numbers`. Lines that don't parse or are out of range are skipped.
fn parse_profiles(s: &str) -> Vec<Profile> {
    s.lines().filter_map(|l| {
        let (name, nums) = l.split_once('\t')?;
        let n: Vec<f64> = nums.split(' ').map(|x| x.parse().ok()).collect::<Option<_>>()?;
        let ok = n.len() == 9 && n.chunks(3).all(|c| (0.0..=100.0).contains(&c[0]) && (0.0..=100.0).contains(&c[1]) && (0.30..=2.80).contains(&c[2]));
        ok.then(|| (name.to_string(), std::array::from_fn(|ch| std::array::from_fn(|k| n[ch * 3 + k]))))
    }).collect()
}

fn format_profiles(p: &[Profile]) -> String {
    p.iter().map(|(name, v)| {
        format!("{name}\t{}\n", v.iter().flatten().map(|x| x.to_string()).collect::<Vec<_>>().join(" "))
    }).collect()
}

/// The profiles file as found on disk. `source` is set when it exists but some of it couldn't be read.
struct ProfileFile { profiles: Vec<Profile>, source: Option<std::path::PathBuf> }

/// Err means the file is there but couldn't be opened, so nothing may be saved over it.
fn read_profiles(paths: &[std::path::PathBuf]) -> Result<ProfileFile, String> {
    for path in paths {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("Couldn't read your saved profiles ({e}). Saving is off so they aren't overwritten. Reopen ColorTune to try again.")),
        };
        let text = String::from_utf8_lossy(&bytes);
        let text = text.trim_start_matches('\u{feff}'); // Notepad may add a byte order mark
        let profiles = parse_profiles(text);
        let whole = std::str::from_utf8(&bytes).is_ok() && profiles.len() == text.lines().filter(|l| !l.trim().is_empty()).count();
        return Ok(ProfileFile { profiles, source: (!whole).then(|| path.clone()) });
    }
    Ok(ProfileFile { profiles: vec![], source: None })
}

fn load_profiles() -> Result<ProfileFile, String> {
    // Fall back to the file from before the rename; the next save writes the new location.
    let old = profiles_path().parent().unwrap().with_file_name("nvcolor").join("profiles.txt");
    read_profiles(&[profiles_path(), old])
}

fn settings_path() -> std::path::PathBuf { profiles_path().with_file_name("settings.txt") }

/// None if there is no such file.
fn read_file(path: &std::path::Path) -> std::io::Result<Option<String>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(String::from_utf8_lossy(&b).trim_start_matches('\u{feff}').to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Copies `path` into `dir` under a backup name that isn't taken yet.
fn back_up(path: &std::path::Path, dir: &std::path::Path) -> std::io::Result<()> {
    let to = (1..).map(|n| dir.join(format!("profiles.backup{n}.txt"))).find(|p| !p.exists()).unwrap();
    std::fs::create_dir_all(dir)?;
    std::fs::copy(path, to).map(|_| ())
}

/// Writes a new file and swaps it in, so a crash halfway can't leave a cut-off one.
fn write_file(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let done = std::fs::File::create(&tmp)
        .and_then(|mut f| { f.write_all(text.as_bytes())?; f.sync_all() })
        .and_then(|_| std::fs::rename(&tmp, path));
    if done.is_err() { let _ = std::fs::remove_file(&tmp); }
    done
}

/// What was last applied to each display, by any ColorTune window or command. Lets a new window recognise
/// its own colours, and an open one pick up commands instead of undoing them.
type Applied = HashMap<String, Entry>;

/// `stamp` makes applying the same settings again count as news.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Entry { stamp: u128, vals: Settings, known: [bool; 3] }

fn applied_path() -> std::path::PathBuf { profiles_path().with_file_name("applied.txt") }

/// One display per line: `id<TAB>stamp` and then brightness, contrast, gamma per channel, or `-` for a channel we don't know.
fn format_applied(a: &Applied) -> String {
    a.iter().map(|(id, e)| {
        let ch = |ch: usize| if e.known[ch] { e.vals[ch].map(|x| x.to_string()).join(" ") } else { "-".into() };
        format!("{id}\t{}\t{}\t{}\t{}\n", e.stamp, ch(0), ch(1), ch(2))
    }).collect()
}

fn parse_applied(s: &str) -> Applied {
    s.lines().filter_map(|l| {
        let f: Vec<&str> = l.split('\t').collect();
        if f.len() != 5 { return None }
        let mut e = Entry { stamp: f[1].parse().ok()?, vals: [DEFAULT; 3], known: [false; 3] };
        for ch in 0..3 {
            if f[ch + 2] == "-" { continue }
            let n: Vec<f64> = f[ch + 2].split(' ').map(|x| x.parse().ok()).collect::<Option<_>>()?;
            let v: [f64; 3] = n.try_into().ok()?;
            if !(0..3).all(|k| (SLIDERS[k].0..=SLIDERS[k].1).contains(&v[k])) { return None }
            (e.vals[ch], e.known[ch]) = (v, true);
        }
        Some((f[0].to_string(), e))
    }).collect()
}

/// None if the file can't be read right now (e.g. another ColorTune is just replacing it).
fn load_applied() -> Option<Applied> {
    match std::fs::read_to_string(applied_path()) {
        Ok(s) => Some(parse_applied(&s)),
        Err(e) => (e.kind() == std::io::ErrorKind::NotFound).then(HashMap::new),
    }
}

fn save_applied(a: &Applied) -> std::io::Result<()> { write_file(&applied_path(), &format_applied(a)) }

const ICM_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ICM";
// (min, max, unit, decimals) for brightness, contrast, gamma
const SLIDERS: [(f64, f64, &str, usize); 3] = [(0.0, 100.0, "%", 0), (0.0, 100.0, "%", 0), (0.30, 2.80, "", 2)];

/// How far each ramp entry may stray from normal, in 1/256 steps. Windows' default is 128;
/// the GdiIcmGammaRange registry value changes it, and 256 means no limit.
fn gamma_limit() -> u32 {
    let (mut v, mut len) = (0u32, 4u32);
    let r = unsafe {
        RegGetValueW(HKLM, wide(ICM_KEY).as_ptr(), wide("GdiIcmGammaRange").as_ptr(), 0x10, null_mut(), &mut v as *mut u32 as *mut u8, &mut len)
    };
    if r == 0 { v.min(256) } else { 128 }
}

/// Measured on Windows 11: entry `v` at index `i` is accepted iff |(v >> 8) - i| <= limit.
fn within_limit(c: &[u16; 256], limit: u32) -> bool {
    limit >= 256 || c.iter().enumerate().all(|(i, &v)| ((v >> 8) as i32 - i as i32).unsigned_abs() <= limit)
}

fn allowed(v: [f64; 3], limit: u32) -> bool {
    limit >= 256 || within_limit(&curve(v[0], v[1], v[2]), limit)
}

/// The stretch of slider `k` around its current value that Windows accepts, given the other two.
fn slider_range(v: [f64; 3], k: usize, limit: u32) -> (f64, f64) {
    let (lo, hi, _, dec) = SLIDERS[k];
    if !allowed(v, limit) { return (lo, hi) } // already outside (e.g. limit just restored): don't trap the slider
    let step = 10f64.powi(-(dec as i32));
    let ok = |x: f64| { let mut t = v; t[k] = x; allowed(t, limit) };
    let (mut a, mut b) = (v[k], v[k]);
    while a - step >= lo - 1e-9 && ok(a - step) { a -= step }
    while b + step <= hi + 1e-9 && ok(b + step) { b += step }
    (a.max(lo), b.min(hi))
}

/// Same, for several channels moved together: the stretch all of them accept. None if there isn't one.
fn shared_range(vals: &Settings, channels: &[usize], k: usize, limit: u32) -> Option<(f64, f64)> {
    let mut seen: Vec<[f64; 3]> = Vec::new();
    let mut r = (SLIDERS[k].0, SLIDERS[k].1);
    for &ch in channels {
        if seen.contains(&vals[ch]) { continue } // identical channels are the usual case; don't redo the search
        let (a, b) = slider_range(vals[ch], k, limit);
        r = (r.0.max(a), r.1.min(b));
        seen.push(vals[ch]);
    }
    (r.0 <= r.1).then_some(r)
}

/// Runs reg.exe elevated (Windows shows its admin prompt) to set or remove GdiIcmGammaRange.
fn set_limit_lifted(lift: bool) -> Result<(), String> {
    let params = if lift {
        format!(r#"add "HKLM\{ICM_KEY}" /v GdiIcmGammaRange /t REG_DWORD /d 256 /f"#)
    } else {
        format!(r#"delete "HKLM\{ICM_KEY}" /v GdiIcmGammaRange /f"#)
    };
    // Full path: a bare "reg.exe" could pick up a file of that name from the folder ColorTune was started in, as admin.
    let mut buf = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() { return Err("Couldn't find the Windows system folder.".into()) }
    let dir = wstr(&buf);
    let r = unsafe {
        ShellExecuteW(0, wide("runas").as_ptr(), wide(&format!(r"{dir}\reg.exe")).as_ptr(), wide(&params).as_ptr(), wide(&dir).as_ptr(), 0)
    };
    if r > 32 { Ok(()) } else { Err("Admin permission wasn't given, so the Windows limit is unchanged.".into()) }
}

/// More than 1/256 off anywhere means something else replaced our curve; less is driver rounding.
fn curve_differs(a: &[u16; 256], b: &[u16; 256]) -> bool {
    a.iter().zip(b).any(|(x, y)| x.abs_diff(*y) > 256)
}

fn current_ramp(display: &DisplayDevice) -> Option<Ramp> {
    unsafe {
        let dc = CreateDCW(display.name.as_ptr(), display.name.as_ptr(), null(), null());
        if dc == 0 { return None }
        let mut ramp: Ramp = [[0; 256]; 3];
        let ok = GetDeviceGammaRamp(dc, &mut ramp);
        DeleteDC(dc);
        (ok != 0).then_some(ramp)
    }
}

/// What ColorTune knows about one display's colours.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Look {
    vals: Settings,
    known: [bool; 3], // false: this channel holds a curve the sliders can't express (e.g. a calibration profile)
    owned: bool,      // changed in this window, so it's ours to keep applied
}

impl Look {
    fn read(d: &DisplayDevice) -> Look {
        let found: [Option<[f64; 3]>; 3] = current_ramp(d).map_or([None; 3], |r| std::array::from_fn(|ch| fit(&r[ch])));
        Look { vals: found.map(|f| f.unwrap_or(DEFAULT)), known: found.map(|f| f.is_some()), owned: false }
    }

    /// Like `read`, but if the display still shows what ColorTune last applied, it's ours again.
    fn resume(d: &DisplayDevice, last: Option<&Entry>) -> Look {
        match (last, current_ramp(d)) {
            (Some(e), Some(ramp)) if e.shown_on(&ramp) => Look::from(e),
            _ => Look::read(d),
        }
    }

    fn from(e: &Entry) -> Look { Look { vals: e.vals, known: e.known, owned: true } }

    fn entry(&self) -> Entry {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        Entry { stamp, vals: self.vals, known: self.known }
    }

    /// Channels to put back if something else changes them.
    fn kept(&self) -> Vec<usize> {
        if !self.owned || self.vals == [DEFAULT; 3] { return vec![] } // at the defaults, leave the display alone
        (0..3).filter(|&ch| self.known[ch]).collect()
    }
}

impl Entry {
    fn shown_on(&self, ramp: &Ramp) -> bool {
        self.known.contains(&true)
            && (0..3).all(|ch| !self.known[ch] || !curve_differs(&ramp[ch], &curve(self.vals[ch][0], self.vals[ch][1], self.vals[ch][2])))
    }
}

/// Shared between the window and the watcher thread. Held while writing a ramp, so the two never race.
#[derive(Default)]
struct Shared {
    config: Config,
    profiles: Vec<Profile>,
    games: Games,
    hotkey_thread: u32,       // 0 until it runs
    hotkeys_paused: bool,     // while the window waits for a new hotkey to be pressed
    hotkeys_taken: Vec<Chord>, // ones Windows wouldn't give us
    notice: Option<String>,   // problem for the window to show
    closing: bool,
    displays: Vec<Monitor>,
    looks: HashMap<String, Look>,
    applied: Applied, // applied.txt as we last saw or wrote it
    dirty: Vec<String>, // displays changed in this window but not written there yet
}

impl Shared {
    /// Take over what other ColorTune processes applied since last time. True if there was anything.
    fn sync(&mut self, file: Applied) -> bool {
        let mut news = false;
        for (id, e) in &file {
            if self.applied.get(id) == Some(e) { continue }
            self.looks.insert(id.clone(), Look::from(e));
            self.dirty.retain(|d| d != id); // theirs is newer
            news = true;
        }
        self.applied = file;
        news
    }

    /// Record this window's changes, so commands and the next window know about them.
    fn flush(&mut self) {
        if self.dirty.is_empty() { return }
        for id in std::mem::take(&mut self.dirty) {
            match self.looks.get(&id) {
                Some(l) if l.owned => { self.applied.insert(id, l.entry()); }
                _ => { self.applied.remove(&id); } // a game put someone else's colours back
            }
        }
        let _ = save_applied(&self.applied); // only costs recognising these colours next time
    }

    fn remember(&mut self, id: &str, look: Look) {
        self.looks.insert(id.into(), look);
        if !self.dirty.iter().any(|d| d == id) { self.dirty.push(id.into()) } // the watcher writes it, so dragging a slider doesn't hit the disk every frame
    }

    /// Apply a whole profile to a display.
    fn set(&mut self, m: &Monitor, vals: Settings) -> Result<(), String> {
        apply(&m.dev, &[0, 1, 2], &vals)?;
        self.remember(&m.id, Look { vals, known: [true; 3], owned: true });
        Ok(())
    }

    fn profile(&self, name: &str) -> Option<Settings> { self.profiles.iter().find(|p| p.0 == name).map(|p| p.1) }

    fn press(&mut self, h: &Hotkey) {
        let Some(vals) = self.profile(&h.profile) else { return };
        for m in self.displays.clone().iter().filter(|m| is_target(&h.on, m)) {
            if let Err(e) = self.set(m, vals) { self.notice = Some(format!("{}: {e}", h.chord)) }
        }
    }

    /// Whether our colours are what to go back to after a game. Not if another program, such as a calibration loader,
    /// replaced them; but plain defaults on screen probably mean the game itself just reset them.
    fn still_ours(&self, l: &Look, d: &DisplayDevice) -> bool {
        (self.config.keep && !l.kept().is_empty())
            || current_ramp(d).is_none_or(|r| l.entry().shown_on(&r) || r.iter().all(|c| !curve_differs(c, &curve(50.0, 50.0, 1.0))))
    }

    /// Apply the profiles of games that started, and put the old colours back for ones that closed.
    /// True if anything changed.
    fn play(&mut self, running: &std::collections::HashSet<String>) -> bool {
        self.games.update(running, &self.config.games);
        let mut news = false;
        for m in self.displays.clone() {
            let want = self.games.wanted(&self.config.games, &self.profiles, &m).cloned();
            let was = self.games.active.get(&m.id).cloned();
            if was.as_ref().map(|a| &a.rule) == want.as_ref() { continue }
            let now = self.looks.get(&m.id).copied().filter(|l| l.owned && (was.is_some() || self.still_ours(l, &m.dev))).unwrap_or_else(|| Look::read(&m.dev));
            // Colours picked by hand during the game stay.
            let untouched = was.filter(|a| now.known == [true; 3] && now.vals == a.set);
            news = true;
            let Some(rule) = want else {
                if let Some(a) = untouched {
                    if apply_curves(&m.dev, &a.undo()).is_err() { continue } // display busy? try again next second
                    self.remember(&m.id, a.before);
                }
                self.games.active.remove(&m.id);
                continue;
            };
            let vals = self.profile(&rule.profile).unwrap_or([DEFAULT; 3]);
            let limit = gamma_limit();
            let blocked = !vals.iter().all(|v| allowed(*v, limit));
            if blocked {
                self.notice = Some(format!("Windows blocked \"{}\" for {} because it's too far from normal colours. Remove the Windows limit to use it.", rule.profile, rule.exe));
            }
            let (before, ramp) = untouched.map_or_else(|| (now, current_ramp(&m.dev)), |a| (a.before, a.ramp));
            if !blocked && self.set(&m, vals).is_err() { continue } // a starting game may be switching the display's mode: try again next second
            self.games.active.insert(m.id.clone(), Active { rule, before, ramp, set: if blocked { now.vals } else { vals } });
        }
        // Unplugged during the game: have the old colours ready for when it's back.
        let gone: Vec<String> = self.games.active.iter()
            .filter(|(id, a)| !running.contains(&a.rule.exe) && !self.displays.iter().any(|m| m.id == **id)).map(|(id, _)| id.clone()).collect();
        for id in gone {
            let a = self.games.active.remove(&id).unwrap();
            if self.looks.get(&id).is_some_and(|l| l.vals == a.set) { self.remember(&id, a.before) }
        }
        news
    }
}

/// Every second: notice plugged/unplugged displays, and put back colours that something else reset
/// (games in exclusive fullscreen do that when they switch display mode).
// ponytail: 1 s polling, a few cheap GDI calls per display; an event hook would need far more code
fn watch(shared: Arc<Mutex<Shared>>, ctx: egui::Context) {
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let now = displays();
        let running = running();
        let mut s = shared.lock().unwrap();
        if s.closing { return }
        if s.displays != now {
            s.displays = now;
            ctx.request_repaint();
        }
        // Before restoring anything: a command's new colours are not a reset.
        let Some(file) = load_applied() else { continue };
        if s.sync(file) { ctx.request_repaint() }
        if running.is_some_and(|r| s.play(&r)) { ctx.request_repaint() }
        s.flush();
        for m in &s.displays {
            // Games often reset the colours a moment after starting, so a game's profile is always kept.
            if !s.config.keep && !s.games.active.contains_key(&m.id) { continue }
            let Some(look) = s.looks.get(&m.id) else { continue };
            let kept = look.kept();
            if kept.is_empty() { continue }
            let changed = current_ramp(&m.dev).is_some_and(|have| {
                kept.iter().any(|&ch| curve_differs(&have[ch], &curve(look.vals[ch][0], look.vals[ch][1], look.vals[ch][2])))
            });
            if changed { let _ = apply(&m.dev, &kept, &look.vals); } // rejected? try again next second
        }
    }
}

/// Hotkeys belong to the thread that registers them, and arrive there as messages.
fn listen(shared: Arc<Mutex<Shared>>, ctx: egui::Context) {
    const RELOAD: u32 = 0x8000; // WM_APP
    let mut msg: Msg = unsafe { std::mem::zeroed() };
    unsafe { PeekMessageW(&mut msg, 0, 0, 0, 0) }; // creates this thread's message queue
    loop {
        let hotkeys = {
            let mut s = shared.lock().unwrap();
            s.hotkey_thread = unsafe { GetCurrentThreadId() }; // before reading the list, so no later change is missed
            let list = if s.hotkeys_paused { vec![] } else { s.config.hotkeys.clone() };
            s.hotkeys_taken.clear();
            for (i, h) in list.iter().enumerate() {
                let ok = unsafe { RegisterHotKey(0, i as i32, h.chord.mods | 0x4000, h.chord.vk) }; // MOD_NOREPEAT
                if ok == 0 { s.hotkeys_taken.push(h.chord) }
            }
            list
        };
        ctx.request_repaint();
        loop {
            if unsafe { GetMessageW(&mut msg, 0, 0, 0) } <= 0 { return }
            if msg.message == RELOAD { break }
            let mut s = shared.lock().unwrap();
            if msg.message == 0x312 && !s.closing { // WM_HOTKEY
                if let Some(h) = hotkeys.get(msg.wparam) { s.press(h) }
                ctx.request_repaint();
            }
        }
        for i in 0..hotkeys.len() { unsafe { UnregisterHotKey(0, i as i32) }; }
    }
}

const BG: Color32 = Color32::from_rgb(16, 17, 21);
const CARD: Color32 = Color32::from_rgb(25, 27, 33);
const RAISED: Color32 = Color32::from_rgb(38, 41, 50);
const LINE: Color32 = Color32::from_rgb(48, 52, 63);
const TEXT: Color32 = Color32::from_rgb(232, 234, 240);
const MUTED: Color32 = Color32::from_rgb(150, 156, 170);
const ACCENT: Color32 = Color32::from_rgb(98, 148, 255);
const RGB: [Color32; 3] = [Color32::from_rgb(255, 96, 96), Color32::from_rgb(76, 214, 122), Color32::from_rgb(98, 148, 255)];

struct Gui {
    config: Config,
    config_locked: Option<String>, // why settings can't be saved
    undo: Option<Undo>,
    capture: Capture,
    new_game: Game,
    show_licences: bool,
    shared: Arc<Mutex<Shared>>,
    displays: Vec<Monitor>,
    looks: HashMap<String, Look>, // by monitor id; kept while unplugged so a replug gets its colours back
    sel: usize,
    channel: usize, // index into CHANNELS
    profiles: Vec<Profile>,
    unread: Option<std::path::PathBuf>, // profiles file with parts we couldn't read: back it up before saving
    locked: Option<String>,             // why profiles can't be saved at all
    new_name: String,
    error: String,
    show_error: bool, // new error: scroll up to it once
}

enum Action { Set(usize, f64), Reset, Load(usize), Save(String), Delete(usize), Undo, Configure(Config), Capture(String), Lift(bool), MakePrimary }

/// The last profile that was deleted or saved over, and what pointed at it.
struct Undo { at: usize, old: Profile, deleted: bool, hotkeys: Vec<Hotkey>, games: Vec<Game> }

impl Undo {
    fn run(self, profiles: &mut Vec<Profile>, config: &mut Config) {
        match profiles.iter_mut().find(|p| p.0 == self.old.0) {
            Some(p) => p.1 = self.old.1,
            None => profiles.insert(self.at.min(profiles.len()), self.old),
        }
        for h in self.hotkeys { if !config.hotkeys.iter().any(|x| x.chord == h.chord) { config.hotkeys.push(h) } }
        for g in self.games { if !config.games.iter().any(|x| x.exe == g.exe && x.on == g.on) { config.games.push(g) } }
    }
}

/// Waiting for the user to press a new hotkey. `Release`: got it, but don't react to it until the key is up.
enum Capture { Off, Press(String), Release(u32) }

fn target_name(on: &str, displays: &[Monitor]) -> String {
    match on {
        ALL => "All displays".into(),
        MAIN => "Main display".into(),
        id => displays.iter().position(|m| m.id == id).map_or("Unplugged display".into(), |i| format!("Display {}", i + 1)),
    }
}

/// Which display(s) a hotkey or game changes. Nothing to choose with a single one.
fn target_picker(ui: &mut Ui, salt: impl std::hash::Hash + std::fmt::Debug, on: &mut String, displays: &[Monitor]) {
    if displays.len() < 2 && (on == ALL || on == MAIN) { return }
    egui::ComboBox::from_id_salt(salt).width(130.0).selected_text(target_name(on, displays)).show_ui(ui, |ui| {
        for t in [ALL, MAIN].into_iter().chain(displays.iter().map(|m| m.id.as_str())) {
            ui.selectable_value(on, t.to_string(), target_name(t, displays));
        }
    });
}

fn profile_picker(ui: &mut Ui, salt: impl std::hash::Hash + std::fmt::Debug, name: &mut String, profiles: &[Profile]) {
    let shown = if name.is_empty() { "Choose a profile" } else { name.as_str() };
    egui::ComboBox::from_id_salt(salt).width(150.0).truncate().selected_text(shown.to_string()).show_ui(ui, |ui| {
        for (p, _) in profiles { ui.selectable_value(name, p.clone(), p); }
    });
}

fn semibold(size: f32) -> FontId { FontId::new(size, FontFamily::Name("semibold".into())) }
fn muted(t: impl Into<String>) -> RichText { RichText::new(t).color(MUTED).size(13.0) }

fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new().fill(CARD).stroke(Stroke::new(1.0, LINE.gamma_multiply(0.6))).corner_radius(12).inner_margin(16).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui)
    }).inner
}

fn heading(ui: &mut Ui, t: &str) {
    ui.label(RichText::new(t).font(semibold(16.0)).color(TEXT));
}

/// On/off switch with its label.
fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> egui::Response {
    ui.horizontal(|ui| {
        let text = ui.add(egui::Label::new(RichText::new(label).color(TEXT)).selectable(false).sense(Sense::click()));
        let (rect, mut resp) = ui.allocate_exact_size(vec2(38.0, 22.0), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, true, *on, label));
        if resp.clicked() || text.clicked() { *on = !*on; resp.mark_changed() }
        let t = ui.ctx().animate_bool(resp.id, *on);
        let p = ui.painter();
        p.rect_filled(rect, 11.0, RAISED.lerp_to_gamma(ACCENT, t));
        if resp.has_focus() { p.rect_stroke(rect.expand(2.0), 13.0, Stroke::new(1.5, TEXT), StrokeKind::Outside); }
        p.circle_filled(pos2(egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t), rect.center().y), 7.5, Color32::WHITE);
        resp | text
    }).inner
}

/// Clickable monitor picture with the maker's name on the screen.
fn monitor_card(ui: &mut Ui, m: &Monitor, number: usize, selected: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(168.0, 142.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    // some makers repeat their name in the model ("LG ULTRAGEAR")
    let name = if m.model.starts_with(&m.brand) { m.model.clone() } else { format!("{} {}", m.brand, m.model).trim().to_string() };
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, &name));
    let p = ui.painter();
    let bg = if selected { ACCENT.gamma_multiply(0.14) } else if resp.hovered() || resp.has_focus() { RAISED } else { Color32::TRANSPARENT };
    let border = if selected { Stroke::new(1.5, ACCENT) } else { Stroke::new(1.0, LINE) };
    p.rect(rect, 10.0, bg, border, StrokeKind::Inside);

    let top = rect.center_top();
    let bezel = Rect::from_center_size(top + vec2(0.0, 46.0), vec2(104.0, 62.0));
    let stand = if selected { ACCENT.gamma_multiply(0.7) } else { Color32::from_rgb(78, 83, 97) };
    p.rect_filled(Rect::from_center_size(top + vec2(0.0, 81.0), vec2(12.0, 9.0)), 0.0, stand);
    p.rect_filled(Rect::from_center_size(top + vec2(0.0, 86.5), vec2(44.0, 4.0)), 2.0, stand);
    p.rect_filled(bezel, 6.0, stand);
    p.rect_filled(bezel.shrink(3.0), 4.0, if selected { Color32::from_rgb(28, 42, 78) } else { Color32::from_rgb(30, 33, 41) });
    p.text(bezel.center(), Align2::CENTER_CENTER, if m.brand.is_empty() { "?" } else { &m.brand }, semibold(17.0), TEXT);

    let mut job = egui::text::LayoutJob::simple_singleline(name, FontId::proportional(14.0), TEXT);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 16.0);
    let g = p.layout_job(job);
    p.galley(pos2(rect.center().x - g.size().x / 2.0, rect.top() + 95.0), g, TEXT);
    let (label, col) = if m.primary { (format!("Display {number}  ·  Main"), ACCENT) } else { (format!("Display {number}"), MUTED) };
    p.text(top + vec2(0.0, 125.0), Align2::CENTER_CENTER, label, FontId::proportional(12.5), col);
    resp.clicked()
}

/// What the sliders do, drawn: input left to right, output bottom to top.
fn curve_plot(ui: &mut Ui, look: &Look, size: egui::Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter().with_clip_rect(rect);
    p.rect(rect, 8.0, BG, Stroke::new(1.0, LINE), StrokeKind::Inside);
    let area = rect.shrink(8.0);
    for i in 1..4 {
        let f = i as f32 / 4.0;
        p.hline(area.x_range(), egui::lerp(area.y_range(), f), Stroke::new(1.0, RAISED.gamma_multiply(0.7)));
        p.vline(egui::lerp(area.x_range(), f), area.y_range(), Stroke::new(1.0, RAISED.gamma_multiply(0.7)));
    }
    p.extend(egui::Shape::dashed_line(&[area.left_bottom(), area.right_top()], Stroke::new(1.0, MUTED.gamma_multiply(0.6)), 4.0, 4.0));
    let line = |ch: usize, col: Color32| {
        let v = look.vals[ch];
        let pts = curve(v[0], v[1], v[2]).iter().enumerate()
            .map(|(i, &y)| pos2(egui::lerp(area.x_range(), i as f32 / 255.0), egui::lerp(area.bottom()..=area.top(), y as f32 / 65535.0))).collect();
        p.add(egui::Shape::line(pts, Stroke::new(2.0, col)));
    };
    if look.known == [true; 3] && look.vals[0] == look.vals[1] && look.vals[1] == look.vals[2] {
        line(0, TEXT);
    } else {
        (0..3).filter(|&ch| look.known[ch]).for_each(|ch| line(ch, RGB[ch]));
    }
}

impl Gui {
    /// Take over a new display list, reading the real colours of anything we haven't changed ourselves.
    fn adopt(&mut self, displays: Vec<Monitor>) {
        let selected = self.displays.get(self.sel).map(|m| m.id.clone());
        let applied = self.shared.lock().unwrap().applied.clone();
        for m in &displays {
            if self.looks.get(&m.id).is_some_and(|l| l.owned) { continue }
            let look = Look::resume(&m.dev, applied.get(&m.id));
            self.looks.insert(m.id.clone(), look);
            if look.owned { self.shared.lock().unwrap().looks.insert(m.id.clone(), look); }
        }
        self.sel = displays.iter().position(|m| Some(&m.id) == selected.as_ref())
            .or_else(|| displays.iter().position(|m| m.primary)).unwrap_or(0);
        self.displays = displays;
    }

    fn targets(&self) -> Vec<usize> {
        if self.channel == 0 { vec![0, 1, 2] } else { vec![self.channel - 1] }
    }

    /// The list only changes if the file did.
    fn store_profiles(&mut self, p: Vec<Profile>) -> Result<(), String> {
        if let Some(why) = &self.locked { return Err(why.clone()) }
        let path = profiles_path();
        if let Some(src) = &self.unread {
            back_up(src, path.parent().unwrap()).map_err(|e| format!("Couldn't back up your profiles file, so nothing was saved: {e}"))?;
            self.unread = None;
        }
        write_file(&path, &format_profiles(&p)).map_err(|e| format!("Couldn't save profiles: {e}"))?;
        self.profiles = p;
        self.publish();
        Ok(())
    }

    /// Unlike profiles, settings take effect for now even if they can't be saved.
    fn store_config(&mut self, c: Config) -> Result<(), String> {
        self.config = c;
        self.publish();
        if let Some(why) = &self.config_locked { return Err(why.clone()) }
        write_file(&settings_path(), &format_config(&self.config)).map_err(|e| format!("Couldn't save settings: {e}"))
    }

    /// Hand the current profiles, hotkeys and games to the background threads.
    fn publish(&self) {
        let mut s = self.shared.lock().unwrap();
        s.config.clone_from(&self.config);
        s.profiles.clone_from(&self.profiles);
        s.hotkeys_paused = !matches!(self.capture, Capture::Off);
        if s.hotkey_thread != 0 { unsafe { PostThreadMessageW(s.hotkey_thread, 0x8000, 0, 0) }; }
    }

    /// Runs every frame while waiting for a hotkey.
    fn capture_hotkey(&mut self, ctx: &egui::Context) -> Result<(), String> {
        match &self.capture {
            Capture::Off => return Ok(()),
            Capture::Release(vk) => if !key_down(*vk) { self.capture = Capture::Off; self.publish() },
            Capture::Press(profile) => {
                if ctx.input(|i| !i.focused || i.key_pressed(egui::Key::Escape)) {
                    self.capture = Capture::Off;
                    self.publish();
                } else if let Some(chord) = pressed_chord() {
                    let profile = profile.clone();
                    self.capture = Capture::Release(chord.vk);
                    ctx.request_repaint();
                    chord.check()?;
                    if let Some(h) = self.config.hotkeys.iter().find(|h| h.chord == chord && h.profile != profile) {
                        return Err(format!("{chord} is already the hotkey for \"{}\".", h.profile));
                    }
                    let mut c = self.config.clone();
                    match c.hotkeys.iter_mut().find(|h| h.profile == profile) {
                        Some(h) => h.chord = chord,
                        None => c.hotkeys.push(Hotkey { chord, on: ALL.into(), profile }),
                    }
                    return self.store_config(c);
                }
            }
        }
        ctx.request_repaint_after(Duration::from_millis(15));
        Ok(())
    }

    fn perform(&mut self, action: Action) -> Result<(), String> {
        let Some(m) = self.displays.get(self.sel).cloned() else { return Ok(()) };
        let mut look = self.looks[&m.id];
        let channels = match action {
            // Only the slider that moved: channels with different settings keep the rest of theirs.
            Action::Set(k, x) => {
                let t = self.targets();
                for &ch in &t { look.vals[ch][k] = x }
                t
            }
            Action::Reset => { look.vals = [DEFAULT; 3]; vec![0, 1, 2] }
            Action::Load(i) => { look.vals = self.profiles[i].1; vec![0, 1, 2] }
            Action::Save(name) => {
                let mut p = self.profiles.clone();
                let mut undo = None;
                match p.iter().position(|p| p.0 == name) {
                    Some(at) => {
                        let old = std::mem::replace(&mut p[at], (name, look.vals));
                        undo = Some(Undo { at, old, deleted: false, hotkeys: vec![], games: vec![] });
                    }
                    None => p.push((name, look.vals)),
                }
                self.store_profiles(p)?;
                self.undo = undo;
                self.new_name.clear();
                return Ok(());
            }
            Action::Delete(i) => {
                let mut p = self.profiles.clone();
                let old = p.remove(i);
                self.store_profiles(p)?;
                let mut c = self.config.clone();
                let (hotkeys, rest) = c.hotkeys.into_iter().partition(|h| h.profile == old.0);
                c.hotkeys = rest;
                let (games, rest) = c.games.into_iter().partition(|g| g.profile == old.0);
                c.games = rest;
                self.undo = Some(Undo { at: i, old, deleted: true, hotkeys, games });
                return if c == self.config { Ok(()) } else { self.store_config(c) };
            }
            Action::Undo => {
                let Some(undo) = self.undo.take() else { return Ok(()) };
                let (mut p, mut c) = (self.profiles.clone(), self.config.clone());
                undo.run(&mut p, &mut c);
                self.store_profiles(p)?;
                return if c == self.config { Ok(()) } else { self.store_config(c) };
            }
            Action::Configure(c) => return self.store_config(c),
            Action::Capture(profile) => {
                self.capture = Capture::Press(profile);
                self.publish();
                return Ok(());
            }
            Action::Lift(on) => return set_limit_lifted(on),
            Action::MakePrimary => {
                set_primary(&m.dev)?;
                self.adopt(displays());
                return Ok(());
            }
        };
        // On a rejection `look` is dropped, so the sliders never show (or save) values Windows refused.
        let mut s = self.shared.lock().unwrap();
        apply(&m.dev, &channels, &look.vals)?;
        for &ch in &channels { look.known[ch] = true }
        look.owned = true;
        self.looks.insert(m.id.clone(), look);
        s.remember(&m.id, look);
        Ok(())
    }

    fn header(&mut self, ui: &mut Ui, act: &mut Option<Action>) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("ColorTune").font(semibold(26.0)).color(Color32::WHITE));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut keep = self.config.keep;
                toggle(ui, &mut keep, "Keep applied")
                    .on_hover_text("Puts your settings back if a fullscreen game resets them. Works while ColorTune is open (minimised is fine).");
                if keep != self.config.keep { *act = Some(Action::Configure(Config { keep, ..self.config.clone() })) }
            });
        });
    }

    fn display_card(&mut self, ui: &mut Ui, act: &mut Option<Action>) {
        let current = &self.displays[self.sel];
        ui.horizontal(|ui| {
            ui.set_min_height(32.0); // button or label, same height: the cards below shouldn't jump
            heading(ui, "Displays");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if current.primary {
                    ui.label(muted("This is your main display"));
                } else if ui.button("Make main display").on_hover_text("Moves the taskbar and new windows to this display. The arrangement stays the same.").clicked() {
                    *act = Some(Action::MakePrimary);
                }
            });
        });
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
            for (i, m) in self.displays.iter().enumerate() {
                if monitor_card(ui, m, i + 1, self.sel == i) { self.sel = i }
            }
        });
    }

    fn colour_card(&mut self, ui: &mut Ui, act: &mut Option<Action>) {
        ui.horizontal(|ui| {
            heading(ui, "Colour");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Restore defaults").clicked() { *act = Some(Action::Reset) }
            });
        });
        ui.add_space(8.0);

        let look = self.looks[&self.displays[self.sel].id];
        let limit = gamma_limit();
        ui.horizontal_top(|ui| {
            const PLOT: f32 = 210.0;
            let wide = ui.available_width() > 560.0;
            let left = if wide { ui.available_width() - PLOT - 24.0 } else { ui.available_width() };
            ui.allocate_ui_with_layout(vec2(left, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(left);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (i, name) in CHANNELS.iter().enumerate() {
                        let (on, col) = (self.channel == i, if i == 0 { TEXT } else { RGB[i - 1] });
                        let b = Button::new(RichText::new(*name).color(if on { col } else { MUTED }))
                            .fill(if on { RAISED } else { Color32::TRANSPARENT })
                            .stroke(Stroke::new(1.0, if on { col.gamma_multiply(0.6) } else { Color32::TRANSPARENT }));
                        if ui.add(b).clicked() { self.channel = i }
                    }
                });
                ui.add_space(6.0);

                let targets = self.targets();
                for (k, name) in ["Brightness", "Contrast", "Gamma"].into_iter().enumerate() {
                    let (lo, hi, unit, dec) = SLIDERS[k];
                    let mut x = look.vals[targets[0]][k];
                    let mixed = targets.iter().any(|&ch| look.vals[ch][k] != x);
                    let range = shared_range(&look.vals, &targets, k, limit); // sliders stop where Windows would start refusing
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(name).color(TEXT));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if mixed {
                                ui.label(muted("Channels differ")).on_hover_text("Showing Red. Moving this sets all three channels to the same value.");
                            } else if let Some((a, b)) = range.filter(|&(a, b)| a > lo + 1e-6 || b < hi - 1e-6) {
                                ui.label(muted(format!("Windows limit {a:.dec$}–{b:.dec$}{unit}"))).on_hover_text("Windows blocks values past this point. Remove the limit below to go further.");
                            }
                        });
                    });
                    ui.spacing_mut().slider_width = (ui.available_width() - 64.0).max(80.0);
                    if ui.add(Slider::new(&mut x, lo..=hi).suffix(unit).fixed_decimals(dec)).changed() {
                        if let Some((a, b)) = range { x = x.clamp(a, b) }
                        *act = Some(Action::Set(k, x));
                    }
                }
            });
            if wide {
                ui.add_space(12.0);
                ui.vertical(|ui| curve_plot(ui, &look, vec2(PLOT, PLOT)));
            }
        });

        if look.known.contains(&false) {
            ui.add_space(8.0);
            ui.label(muted("Another program or a calibration profile set some of this display's colours. Moving a slider replaces them."));
        }
        ui.add_space(8.0);
        ui.separator();
        ui.horizontal(|ui| {
            let (text, button, tip) = if limit >= 256 {
                ("Windows limit is off. If extreme values are still blocked, restart Windows.", "Restore limit",
                 "Asks for admin permission, then removes GdiIcmGammaRange.")
            } else {
                ("Windows stops extreme values.", "Remove limit (admin)",
                 "Asks for admin permission, then sets GdiIcmGammaRange = 256. Any app can then push your screen to extremes \
                  (even fully black). May need a Windows restart to take effect.")
            };
            ui.label(muted(text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(button).on_hover_text(tip).clicked() { *act = Some(Action::Lift(limit < 256)) }
            });
        });
    }

    fn profile_card(&mut self, ui: &mut Ui, act: &mut Option<Action>) {
        heading(ui, "Profiles");
        // A profile can't hold a curve the sliders can't express, and saving the defaults in its place would be wrong.
        let savable = self.looks[&self.displays[self.sel].id].known == [true; 3];
        ui.label(muted(if savable { "Save this display's settings and apply them to any display." } else {
            "Can't save this display's colours yet: another program or a calibration profile set some of them. Move a slider with All selected to replace them."
        }));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let edit = ui.add(egui::TextEdit::singleline(&mut self.new_name).hint_text("Profile name").desired_width(240.0).margin(Margin::symmetric(10, 6)));
            let name = self.new_name.trim().replace(['\t', '\n', '\r'], " ");
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let can = savable && !name.is_empty();
            if (ui.add_enabled(can, Button::new("Save current")).clicked() || enter) && can { *act = Some(Action::Save(name)) }
        });
        let taken = self.shared.lock().unwrap().hotkeys_taken.clone();
        // In the deleted row's place, so a double click on Delete can't hit the next profile too.
        let undo_at = self.undo.as_ref().map(|u| (u.at + !u.deleted as usize).min(self.profiles.len()));
        for (i, (name, _)) in self.profiles.iter().enumerate() {
            if undo_at == Some(i) { self.undo_bar(ui, act) }
            let hotkey = self.config.hotkeys.iter().position(|h| h.profile == *name);
            let waiting = matches!(&self.capture, Capture::Press(p) if p == name);
            ui.add_space(2.0);
            Frame::new().fill(BG).corner_radius(8).inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Delete").clicked() { *act = Some(Action::Delete(i)) }
                        if ui.button("Apply").clicked() { *act = Some(Action::Load(i)) }
                        if hotkey.is_none() {
                            let text = if waiting { "Press keys (Esc cancels)" } else { "Set hotkey" };
                            if ui.button(text).on_hover_text("Applies this profile from anywhere, while ColorTune is open (minimised is fine).").clicked() && !waiting {
                                *act = Some(Action::Capture(name.clone()));
                            }
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(egui::Label::new(RichText::new(name).color(TEXT)).truncate()));
                    });
                });
                let Some(h) = hotkey else { return };
                let mut c = self.config.clone();
                ui.horizontal(|ui| {
                    ui.label(muted("Hotkey"));
                    let text = if waiting { "Press keys (Esc cancels)".into() } else { c.hotkeys[h].chord.to_string() };
                    if ui.button(text).on_hover_text("Click to change").clicked() && !waiting { *act = Some(Action::Capture(name.clone())) }
                    target_picker(ui, ("hotkey", i), &mut c.hotkeys[h].on, &self.displays);
                    if ui.button("Remove").clicked() { c.hotkeys.remove(h); }
                });
                if taken.contains(&self.config.hotkeys[h].chord) {
                    ui.label(RichText::new("Another program already uses this hotkey, so it won't work here. Choose a different one.").color(RGB[0]).size(13.0));
                }
                if c != self.config { *act = Some(Action::Configure(c)) }
            });
        }
        if undo_at == Some(self.profiles.len()) { self.undo_bar(ui, act) }
    }

    fn undo_bar(&self, ui: &mut Ui, act: &mut Option<Action>) {
        let Some(u) = &self.undo else { return };
        ui.add_space(2.0);
        Frame::new().fill(ACCENT.gamma_multiply(0.14)).corner_radius(8).inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Undo").clicked() { *act = Some(Action::Undo) }
                    let text = if u.deleted { format!("Deleted \"{}\"", u.old.0) } else { format!("Replaced the colours in \"{}\"", u.old.0) };
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(egui::Label::new(RichText::new(text).color(TEXT)).truncate()));
                });
            });
        });
    }

    fn game_card(&mut self, ui: &mut Ui, act: &mut Option<Action>) {
        heading(ui, "Games");
        if self.profiles.is_empty() {
            ui.label(muted("Save a profile first. Then ColorTune can apply it whenever a game is running."));
            return;
        }
        ui.label(muted("Applies a profile when a game starts, and brings the old colours back when it closes. Works while ColorTune is open (minimised is fine)."));
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.new_game.exe).hint_text("game.exe").desired_width(150.0).margin(Margin::symmetric(10, 6)));
            ui.menu_button("Running apps", |ui| {
                ui.set_min_width(240.0);
                let apps = windowed_apps();
                if apps.is_empty() { ui.label(muted("Start the game, then look here again.")); }
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| for a in apps {
                    if ui.button(&a).clicked() { self.new_game.exe = a; ui.close() }
                });
            });
            if !self.profiles.iter().any(|p| p.0 == self.new_game.profile) { self.new_game.profile.clear() } // deleted meanwhile
            profile_picker(ui, "new game profile", &mut self.new_game.profile, &self.profiles);
            target_picker(ui, "new game display", &mut self.new_game.on, &self.displays);
            let exe = exe_name(&self.new_game.exe);
            if ui.add_enabled(exe.is_some() && !self.new_game.profile.is_empty(), Button::new("Add")).clicked() {
                let new = Game { exe: exe.unwrap(), ..self.new_game.clone() };
                self.new_game.exe.clear();
                let mut c = self.config.clone();
                match c.games.iter_mut().find(|g| g.exe == new.exe && g.on == new.on) {
                    Some(g) => *g = new, // one profile per game and display
                    None => c.games.push(new),
                }
                *act = Some(Action::Configure(c));
            }
        });
        let active: Vec<Game> = self.shared.lock().unwrap().games.active.values().map(|a| a.rule.clone()).collect();
        let mut c = self.config.clone();
        let mut remove = None;
        for (i, g) in c.games.iter_mut().enumerate() {
            let on = active.contains(g);
            ui.add_space(2.0);
            Frame::new().fill(BG).corner_radius(8).inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Remove").clicked() { remove = Some(i) }
                        target_picker(ui, ("game display", i), &mut g.on, &self.displays);
                        profile_picker(ui, ("game profile", i), &mut g.profile, &self.profiles);
                        if on { ui.label(RichText::new("Active").color(RGB[1]).size(13.0)); }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(egui::Label::new(RichText::new(&g.exe).color(TEXT)).truncate()));
                    });
                });
            });
        }
        if let Some(i) = remove { c.games.remove(i); }
        if c != self.config { *act = Some(Action::Configure(c)) }
    }

    fn licences(&mut self, ctx: &egui::Context) {
        let lines: Vec<&str> = LICENCES.lines().collect();
        egui::Window::new("Licences").open(&mut self.show_licences).collapsible(false).default_size([620.0, 480.0]).show(ctx, |ui| {
            ui.label(muted("Software included in ColorTune. In a terminal, \"colortune licences\" prints the same text."));
            ui.add_space(6.0);
            let font = FontId::monospace(12.0);
            let height = ui.fonts_mut(|f| f.row_height(&font));
            egui::ScrollArea::both().auto_shrink(false).show_rows(ui, height, lines.len(), |ui, rows| {
                for l in &lines[rows] { ui.add(egui::Label::new(RichText::new(*l).font(font.clone())).extend()); }
            });
        });
    }
}

impl eframe::App for Gui {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let latest = {
            let mut s = self.shared.lock().unwrap();
            self.looks.extend(s.looks.iter().map(|(id, l)| (id.clone(), *l))); // includes what commands, hotkeys and games applied
            s.looks.retain(|_, l| l.owned); // the rest was only to tell us a game closed
            if let Some(e) = s.notice.take() { (self.error, self.show_error) = (e, true) }
            s.displays.clone()
        };
        if latest != self.displays { self.adopt(latest) }
        if let Err(e) = self.capture_hotkey(ui.ctx()) { (self.error, self.show_error) = (e, true) }

        let mut act = None;
        egui::CentralPanel::default().frame(Frame::new().fill(BG)).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                Frame::new().inner_margin(20).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    self.header(ui, &mut act);
                    if !self.error.is_empty() {
                        let shown = Frame::new().fill(Color32::from_rgb(66, 28, 32)).corner_radius(8).inner_margin(10).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.colored_label(Color32::from_rgb(255, 176, 176), &self.error);
                        });
                        if std::mem::take(&mut self.show_error) { shown.response.scroll_to_me(None) }
                    }
                    ui.add_space(6.0);
                    if self.displays.is_empty() {
                        card(ui, |ui| ui.label("No displays found. They'll show up here once connected."));
                        return;
                    }
                    card(ui, |ui| self.display_card(ui, &mut act));
                    ui.add_space(6.0);
                    card(ui, |ui| self.colour_card(ui, &mut act));
                    ui.add_space(6.0);
                    card(ui, |ui| self.profile_card(ui, &mut act));
                    ui.add_space(6.0);
                    card(ui, |ui| self.game_card(ui, &mut act));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(muted(concat!("ColorTune ", env!("CARGO_PKG_VERSION"))));
                        if ui.link(muted("Licences")).clicked() { self.show_licences = true }
                    });
                });
            });
        });

        if self.show_licences { self.licences(ui.ctx()) }

        if let Some(a) = act {
            self.error = self.perform(a).err().unwrap_or_default();
            self.show_error = !self.error.is_empty();
            ui.ctx().request_repaint(); // the message is drawn at the top, so show it on the next frame
        }
        {
            let mut s = self.shared.lock().unwrap();
            s.displays.clone_from(&self.displays);
        }
        // the elevated reg.exe finishes in the background; re-read the limit shortly after
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }

    fn on_exit(&mut self) {
        let mut s = self.shared.lock().unwrap();
        if let Some(file) = load_applied() { s.sync(file); }
        s.closing = true; // the background threads must not change anything any more
        s.play(&Default::default()); // nobody would put the colours back when the game closes later
        s.flush();
    }
}

/// Windows' own UI font where available, egui's built-in one otherwise.
fn style(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    fonts.families.insert(FontFamily::Name("semibold".into()), fallback);
    let dir = std::path::PathBuf::from(env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into())).join("Fonts");
    for (file, family) in [("segoeui.ttf", FontFamily::Proportional), ("seguisb.ttf", FontFamily::Name("semibold".into()))] {
        if let Ok(bytes) = std::fs::read(dir.join(file)) {
            fonts.font_data.insert(file.into(), Arc::new(FontData::from_owned(bytes)));
            fonts.families.get_mut(&family).unwrap().insert(0, file.into());
        }
    }
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark); // or Windows' light mode swaps in egui's light widgets on our dark background

    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = CARD;
    v.extreme_bg_color = BG;
    v.selection.bg_fill = ACCENT;
    v.slider_trailing_fill = true;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE.gamma_multiply(0.7));
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    let hover = Color32::from_rgb(52, 56, 68);
    for (w, fill, edge) in [(&mut v.widgets.inactive, RAISED, LINE), (&mut v.widgets.hovered, hover, MUTED), (&mut v.widgets.active, hover, ACCENT)] {
        (w.bg_fill, w.weak_bg_fill) = (fill, fill);
        w.bg_stroke = Stroke::new(1.0, edge);
        w.fg_stroke = Stroke::new(1.0, TEXT);
        w.corner_radius = CornerRadius::same(7);
        w.expansion = 0.0;
    }
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.interact_size.y = 26.0;
        for (_, f) in s.text_styles.iter_mut() { f.size += 1.5 }
    });
}

fn main() {
    let mut args = env::args().skip(1);
    let cmd = args.next().unwrap_or_default();
    let list = displays();

    if cmd.is_empty() {
        if already_open() { return }
        let (config, config_locked) = match load_config(&settings_path()) {
            Ok(c) => (c, None),
            Err(e) => (Config::default(), Some(e)),
        };
        let shared = Arc::new(Mutex::new(Shared { displays: list.clone(), applied: load_applied().unwrap_or_default(), ..Default::default() }));
        let (profiles, unread, locked) = match load_profiles() {
            Ok(f) => (f.profiles, f.source, None),
            Err(e) => (vec![], None, Some(e)),
        };
        let error = locked.clone().or(unread.as_ref().map(|_| {
            "Some of your saved profiles couldn't be read. The original file will be backed up before anything is saved over it.".to_string()
        })).or(config_locked.clone()).unwrap_or_default();
        let mut gui = Gui {
            config, config_locked, undo: None, capture: Capture::Off, show_licences: false,
            new_game: Game { exe: String::new(), on: MAIN.into(), profile: String::new() },
            shared: shared.clone(), displays: vec![], looks: HashMap::new(), sel: 0, channel: 0,
            profiles, unread, locked, new_name: String::new(), error, show_error: false,
        };
        gui.publish();
        gui.adopt(list);
        let opts = eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([760.0, 800.0]).with_min_inner_size([480.0, 420.0])
                .with_icon(Arc::new(egui::IconData { rgba: icon::icon_rgba(64), width: 64, height: 64 })),
            ..Default::default()
        };
        eframe::run_native("ColorTune", opts, Box::new(|cc| {
            style(&cc.egui_ctx);
            let ctx = cc.egui_ctx.clone();
            let (shared2, ctx2) = (shared.clone(), ctx.clone());
            std::thread::spawn(move || watch(shared, ctx));
            std::thread::spawn(move || listen(shared2, ctx2));
            Ok(Box::new(gui))
        }))
        .unwrap_or_else(|e| fail(&e.to_string()));
        return;
    }

    unsafe { AttachConsole(u32::MAX) }; // ATTACH_PARENT_PROCESS, so CLI output shows in the terminal
    if cmd == "list" {
        for (i, m) in list.iter().enumerate() {
            println!("{}: {} {} ({}){}", i + 1, m.brand, m.model, wstr(&m.dev.name), if m.primary { " - main display" } else { "" });
        }
        return;
    }
    if cmd == "licences" {
        use std::io::Write;
        let _ = std::io::stdout().write_all(LICENCES.as_bytes()); // println would panic if piped into something that stops reading
        return;
    }
    if !["set", "reset", "apply", "primary"].contains(&cmd.as_str()) { fail(USAGE) }

    let profile = (cmd == "apply").then(|| {
        let name = args.next().unwrap_or_else(|| fail(USAGE));
        let file = load_profiles().unwrap_or_else(|e| fail(&e));
        let hint = if file.source.is_some() { " (part of the profiles file couldn't be read)" } else { "" };
        file.profiles.into_iter().find(|p| p.0 == name).unwrap_or_else(|| fail(&format!("no profile named \"{name}\"{hint}")))
    });
    let n: usize = arg(args.next(), 1, list.len().max(1), "display");
    let monitor = list.get(n - 1).unwrap_or_else(|| fail("no displays found"));
    if let Some((name, v)) = profile {
        apply_and_record(monitor, &[0, 1, 2], &v).unwrap_or_else(|e| fail(&e));
        println!("display {n}: applied profile \"{name}\"");
        return;
    }
    if cmd == "primary" {
        set_primary(&monitor.dev).unwrap_or_else(|e| fail(&e));
        println!("display {n} is now the main display");
        return;
    }

    let (mut b, mut c, mut g, mut channels) = (50.0, 50.0, 1.0, vec![0, 1, 2]);
    if cmd == "set" {
        while let Some(flag) = args.next() {
            match flag.as_str() {
                "--brightness" => b = arg(args.next(), 0.0, 100.0, "brightness"),
                "--contrast" => c = arg(args.next(), 0.0, 100.0, "contrast"),
                "--gamma" => g = arg(args.next(), 0.30, 2.80, "gamma"),
                "--channel" => channels = match args.next().as_deref() {
                    Some("all") => vec![0, 1, 2],
                    Some("red") => vec![0],
                    Some("green") => vec![1],
                    Some("blue") => vec![2],
                    _ => fail(USAGE),
                },
                _ => fail(USAGE),
            }
        }
    }
    apply_and_record(monitor, &channels, &[[b, c, g]; 3]).unwrap_or_else(|e| fail(&e));
    println!("display {n}: brightness {b}%, contrast {c}%, gamma {g:.2}");
}

/// `apply` for commands: also notes it in applied.txt, so an open window follows along instead of putting its own colours back.
fn apply_and_record(m: &Monitor, channels: &[usize], v: &Settings) -> Result<(), String> {
    let applied = load_applied();
    let mut look = Look::resume(&m.dev, applied.as_ref().and_then(|a| a.get(&m.id))); // before writing: a read right after can be stale
    apply(&m.dev, channels, v)?;
    for &ch in channels { (look.vals[ch], look.known[ch]) = (v[ch], true) }
    let mut applied = load_applied().or(applied).unwrap_or_default();
    applied.insert(m.id.clone(), look.entry());
    if let Err(e) = save_applied(&applied) { eprintln!("warning: an open ColorTune window may undo this, because applied.txt couldn't be written: {e}") }
    Ok(())
}

fn arg<T: std::str::FromStr + PartialOrd + Copy>(v: Option<String>, lo: T, hi: T, what: &str) -> T {
    v.and_then(|s| s.parse().ok())
        .filter(|x| *x >= lo && *x <= hi)
        .unwrap_or_else(|| fail(&format!("{what} out of range\n{USAGE}")))
}

#[test]
fn defaults_are_identity_and_gamma_brightens() {
    let id = curve(50.0, 50.0, 1.0);
    assert!(id.iter().enumerate().all(|(i, &v)| v == i as u16 * 257));
    assert!(curve(50.0, 50.0, 1.71)[128] > id[128]);
    assert_eq!(curve(0.0, 50.0, 1.0)[0], 0); // clamped, no underflow
}

#[test]
fn profiles_round_trip_and_reject_bad_lines() {
    let p = vec![("Night mode".to_string(), [[40.0, 55.0, 0.9], [45.0, 50.0, 1.0], [30.0, 50.0, 1.2]])];
    assert_eq!(parse_profiles(&format_profiles(&p)), p);
    assert!(parse_profiles("bad\t1 2 3\nzero gamma\t50 50 0 50 50 1 50 50 1\nno tab").is_empty());
}

#[test]
fn windows_limit_matches_measurements() {
    let id: [u16; 256] = std::array::from_fn(|i| i as u16 * 257);
    let with = |i: usize, v: u16| { let mut c = id; c[i] = v; c };
    // measured edges at the default limit (128)
    assert!(within_limit(&with(0, 33023), 128) && !within_limit(&with(0, 33024), 128));
    assert!(within_limit(&with(255, 32512), 128) && !within_limit(&with(255, 32511), 128));
    // measured profiles: the "eye cancer" one was rejected, the rest accepted
    assert!(!allowed([70.0, 50.0, 2.8], 128));
    assert!(allowed([60.0, 50.0, 1.5], 128) && allowed([50.0, 50.0, 2.8], 128) && allowed([70.0, 50.0, 1.0], 128));
    assert!(allowed([70.0, 50.0, 2.8], 256)); // limit lifted
    // at brightness 70 the gamma slider stops short of 2.80, but includes 1.00
    let (lo, hi) = slider_range([70.0, 50.0, 1.0], 2, 128);
    assert!(lo <= 1.0 && hi > 1.0 && hi < 2.8 && allowed([70.0, 50.0, hi], 128) && !allowed([70.0, 50.0, hi + 0.01], 128));
}

#[test]
fn detects_reset_curve_but_not_rounding() {
    let mine = curve(60.0, 50.0, 1.4);
    assert!(curve_differs(&mine, &curve(50.0, 50.0, 1.0)));
    let mut rounded = mine;
    rounded[100] = rounded[100].saturating_add(200); // driver rounding on read-back
    assert!(!curve_differs(&mine, &rounded));
}

#[test]
fn reads_slider_values_back_from_a_curve() {
    for v in [DEFAULT, [60.0, 50.0, 1.4], [35.0, 70.0, 0.8], [70.0, 20.0, 1.0], [50.0, 50.0, 2.8], [55.5, 50.0, 1.2]] {
        assert_eq!(fit(&curve(v[0], v[1], v[2])), Some(v));
        if v[0].fract() != 0.0 { continue }
        // drivers may only keep the top byte; what we read back must still look the same
        let coarse = curve(v[0], v[1], v[2]).map(|y| y & 0xFF00);
        let f = fit(&coarse).unwrap();
        assert!(!curve_differs(&coarse, &curve(f[0], f[1], f[2])));
    }
    let wobbly: [u16; 256] = std::array::from_fn(|i| (i as f64 * 257.0 + 4000.0 * (i as f64 / 15.0).sin()).clamp(0.0, 65535.0) as u16);
    assert_eq!(fit(&wobbly), None); // a calibration curve is not ours to guess at
}

#[test]
fn all_channels_range_suits_every_channel() {
    let vals = [[70.0, 50.0, 1.0], [50.0, 50.0, 1.0], [30.0, 50.0, 1.0]];
    let (lo, hi) = shared_range(&vals, &[0, 1, 2], 2, 128).unwrap();
    for v in vals { assert!(allowed([v[0], v[1], lo], 128) && allowed([v[0], v[1], hi], 128)) }
}

#[test]
fn only_our_own_known_channels_are_kept() {
    let mut l = Look { vals: [[60.0, 50.0, 1.0], DEFAULT, DEFAULT], known: [true, false, true], owned: false };
    assert!(l.kept().is_empty());
    l.owned = true;
    assert_eq!(l.kept(), [0, 2]);
    l.vals = [DEFAULT; 3];
    assert!(l.kept().is_empty());
}

#[test]
fn new_primary_moves_to_origin_and_keeps_the_arrangement() {
    assert_eq!(layout_with_primary(&[(0, 0), (1920, -200), (-1280, 0)], 1), [(-1920, 200), (0, 0), (-3200, 200)]);
}

#[test]
fn devmode_matches_the_windows_layout() {
    assert_eq!(std::mem::size_of::<DevMode>(), 220);
    assert_eq!((std::mem::offset_of!(DevMode, fields), std::mem::offset_of!(DevMode, x), std::mem::offset_of!(DevMode, width)), (72, 76, 172));
}

#[test]
fn edid_name_and_brand() {
    let mut e = [0u8; 128];
    e[8..10].copy_from_slice(&((1u16 << 10) | (15 << 5) | 3).to_be_bytes()); // "AOC"
    e[54..72].copy_from_slice(b"\0\0\0\xFC\x0027G1G4\n      ");
    assert_eq!(parse_edid(&e), Some(("AOC".into(), "27G1G4".into())));
    e[8..10].copy_from_slice(&((1u16 << 10) | (3 << 5) | 9).to_be_bytes()); // "ACI"
    assert_eq!(parse_edid(&e).unwrap().0, "ASUS");
}

#[cfg(test)]
fn temp_dir(name: &str) -> std::path::PathBuf {
    let d = env::temp_dir().join(format!("colortune-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn damaged_profiles_are_noticed_and_backed_up() {
    let d = temp_dir("profiles");
    let f = d.join("profiles.txt");
    let read = || read_profiles(&[f.clone(), d.join("old.txt")]);
    assert!(read().unwrap().source.is_none()); // no file yet is fine
    let good = "Night\t40 55 0.9 45 50 1 30 50 1.2\n";

    std::fs::write(&f, format!("\u{feff}{good}\n")).unwrap(); // BOM and blank line are harmless
    let r = read().unwrap();
    assert!(r.source.is_none() && r.profiles[0].0 == "Night");

    std::fs::write(&f, format!("{good}broken\t1 2\n")).unwrap();
    let r = read().unwrap();
    assert_eq!((r.profiles.len(), r.source.as_ref()), (1, Some(&f)));

    let ansi = [good.as_bytes(), b"Caf\xE9\t50 50 1 50 50 1 50 50 1\n"].concat();
    std::fs::write(&f, &ansi).unwrap();
    let r = read().unwrap();
    assert_eq!((r.profiles.len(), r.source.as_ref()), (2, Some(&f)));
    back_up(&f, &d).unwrap();
    write_file(&f, good).unwrap();
    back_up(&f, &d).unwrap(); // doesn't replace the first backup
    assert_eq!(std::fs::read(d.join("profiles.backup1.txt")).unwrap(), ansi);
    assert_eq!(std::fs::read_to_string(&f).unwrap(), good);
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 3); // no temporary file left

    std::fs::remove_file(&f).unwrap();
    std::fs::create_dir(&f).unwrap(); // exists but can't be read
    assert!(read().is_err());
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn applied_colours_round_trip_and_are_recognised() {
    let e = Entry { stamp: 7, vals: [[60.0, 50.0, 1.4], DEFAULT, [55.5, 50.0, 1.0]], known: [true, false, true] };
    let a = Applied::from([(r"\\?\DISPLAY#AOC2704#5&1a2b".to_string(), e)]);
    assert_eq!(parse_applied(&format_applied(&a)), a);
    assert!(parse_applied("x\t1\t50 50 1\t50 50 9\t-\ny\t1\t-\nz").is_empty());

    let mut ramp: Ramp = e.vals.map(|v| curve(v[0], v[1], v[2]));
    ramp[1] = [0; 256]; // unknown channel: can't be compared, so doesn't count
    assert!(e.shown_on(&ramp));
    ramp[0] = curve(50.0, 50.0, 1.0);
    assert!(!e.shown_on(&ramp));
}

#[test]
fn window_follows_commands_but_not_old_news() {
    let entry = |stamp, b| Entry { stamp, vals: [[b, 50.0, 1.0]; 3], known: [true; 3] };
    let file = |e| Applied::from([("a".to_string(), e)]);
    let mut s = Shared { applied: file(entry(1, 60.0)), ..Default::default() };
    assert!(!s.sync(file(entry(1, 60.0))) && s.looks.is_empty()); // was there before the window opened

    s.looks.insert("a".into(), Look::from(&entry(0, 40.0)));
    s.dirty.push("a".into());
    assert!(!s.sync(file(entry(1, 60.0))) && s.looks["a"].vals[0][0] == 40.0 && s.dirty.len() == 1); // our own unsaved change stays

    assert!(s.sync(file(entry(2, 60.0))) && s.dirty.is_empty()); // same settings, applied again by a command
    assert_eq!(s.looks["a"].vals[0][0], 60.0);
    assert_eq!(s.looks["a"].kept(), [0, 1, 2]);
}

#[test]
fn undo_brings_back_a_profile_and_what_used_it() {
    let p = |n: &str, b: f64| (n.to_string(), [[b, 50.0, 1.0]; 3]);
    let hotkey = |keys, n: &str| Hotkey { chord: Chord::parse(keys).unwrap(), on: ALL.into(), profile: n.into() };
    let game = Game { exe: "cs2.exe".into(), on: MAIN.into(), profile: "B".into() };
    let undo = || Undo { at: 1, old: p("B", 60.0), deleted: true, hotkeys: vec![hotkey("F6", "B")], games: vec![game.clone()] };

    let (mut profiles, mut c) = (vec![p("A", 50.0), p("C", 40.0)], Config { keep: false, ..Default::default() });
    undo().run(&mut profiles, &mut c);
    assert_eq!(profiles, [p("A", 50.0), p("B", 60.0), p("C", 40.0)]);
    assert!(!c.keep && c.hotkeys == [hotkey("F6", "B")] && c.games == [game.clone()]);

    // saved over, and the hotkey was given to another profile since
    let (mut profiles, mut c) = (vec![p("B", 10.0)], Config { hotkeys: vec![hotkey("F6", "A")], ..Default::default() });
    undo().run(&mut profiles, &mut c);
    assert!(profiles == [p("B", 60.0)] && c.hotkeys == [hotkey("F6", "A")]);
}
