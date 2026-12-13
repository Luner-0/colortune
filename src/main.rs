// Desktop colour settings: brightness / contrast / gamma per display and channel,
// applied through the Windows gamma ramp (same mechanism the control panel uses).
#![windows_subsystem = "windows"] // no console window; the CLI re-attaches to the terminal it was started from
use eframe::egui::{self, vec2, Align2, Color32, ComboBox, FontId, Frame, Rect, RichText, Sense, Slider, Stroke, StrokeKind, Ui};
use std::{env, process::exit, ptr::{null, null_mut}, sync::{Arc, Mutex}, time::Duration};

mod icon;

#[repr(C)]
#[derive(Clone)]
struct DisplayDevice { cb: u32, name: [u16; 32], string: [u16; 128], flags: u32, id: [u16; 128], key: [u16; 128] }

type Ramp = [[u16; 256]; 3];

#[link(name = "user32")]
extern "system" {
    fn EnumDisplayDevicesW(dev: *const u16, i: u32, dd: *mut DisplayDevice, flags: u32) -> i32;
}
#[link(name = "gdi32")]
extern "system" {
    fn CreateDCW(drv: *const u16, dev: *const u16, out: *const u16, init: *const u8) -> isize;
    fn DeleteDC(dc: isize) -> i32;
    fn GetDeviceGammaRamp(dc: isize, ramp: *mut Ramp) -> i32;
    fn SetDeviceGammaRamp(dc: isize, ramp: *const Ramp) -> i32;
}
#[link(name = "advapi32")]
extern "system" {
    fn RegGetValueW(key: isize, sub: *const u16, val: *const u16, flags: u32, ty: *mut u32, data: *mut u8, len: *mut u32) -> i32;
}
#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(hwnd: isize, op: *const u16, file: *const u16, params: *const u16, dir: *const u16, show: i32) -> isize;
}
#[link(name = "kernel32")]
extern "system" {
    fn AttachConsole(pid: u32) -> i32;
}

const HKLM: isize = 0x8000_0002u32 as i32 as isize;
const ACCENT: Color32 = Color32::from_rgb(120, 190, 60);

const USAGE: &str = "usage:
  colortune            (opens the window)
  colortune list
  colortune set <display> [--channel all|red|green|blue] [--brightness 0-100] [--contrast 0-100] [--gamma 0.30-2.80]
  colortune reset <display>
  colortune apply <profile> <display>   (profiles are saved from the window)
defaults: brightness 50, contrast 50, gamma 1.00";

struct Monitor { dev: DisplayDevice, brand: String, model: String }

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
            let (brand, model) = device(dev.name.as_ptr(), 0, 1) // EDD_GET_DEVICE_INTERFACE_NAME
                .and_then(|m| read_edid(&wstr(&m.id)))
                .and_then(|e| parse_edid(&e))
                .unwrap_or_else(|| (String::new(), "Unknown monitor".into()));
            Monitor { dev, brand, model }
        })
        .collect()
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

/// Replace the given channels' curves in ONE read-modify-write. Separate back-to-back writes
/// per channel don't stick: the next read can return the old ramp and undo the previous channel.
fn apply_curves(display: &DisplayDevice, curves: &[(usize, [u16; 256])]) -> Result<(), &'static str> {
    unsafe {
        let dc = CreateDCW(display.name.as_ptr(), display.name.as_ptr(), null(), null());
        if dc == 0 { return Err("could not open display") }
        let mut ramp: Ramp = [[0; 256]; 3];
        GetDeviceGammaRamp(dc, &mut ramp);
        for &(ch, c) in curves { ramp[ch] = c }
        let ok = SetDeviceGammaRamp(dc, &ramp);
        DeleteDC(dc);
        if ok == 0 {
            return Err("Windows blocked these settings because they're too far from normal colours. Try milder values, \
                  or lift the limit: set DWORD GdiIcmGammaRange = 256 under \
                  HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\ICM and restart.");
        }
    }
    Ok(())
}

fn apply(display: &DisplayDevice, channels: &[usize], c: [u16; 256]) -> Result<(), &'static str> {
    apply_curves(display, &channels.iter().map(|&ch| (ch, c)).collect::<Vec<_>>())
}

fn apply_all(display: &DisplayDevice, v: &Settings) -> Result<(), String> {
    let curves: Vec<_> = (0..3).map(|ch| (ch, curve(v[ch][0], v[ch][1], v[ch][2]))).collect();
    apply_curves(display, &curves).map_err(String::from)
}

const DEFAULT: [f64; 3] = [50.0, 50.0, 1.0]; // brightness, contrast, gamma
const CHANNELS: [&str; 4] = ["All channels", "Red", "Green", "Blue"];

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

fn load_profiles() -> Vec<Profile> {
    // Fall back to the file from before the rename; the next save writes the new location.
    let old = profiles_path().parent().unwrap().with_file_name("nvcolor").join("profiles.txt");
    std::fs::read_to_string(profiles_path()).or_else(|_| std::fs::read_to_string(old))
        .map(|s| parse_profiles(&s)).unwrap_or_default()
}

fn save_profiles(p: &[Profile]) -> Result<(), String> {
    let path = profiles_path();
    std::fs::create_dir_all(path.parent().unwrap())
        .and_then(|_| std::fs::write(&path, format_profiles(p)))
        .map_err(|e| format!("could not save profiles: {e}"))
}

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
    within_limit(&curve(v[0], v[1], v[2]), limit)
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

/// Runs reg.exe elevated (Windows shows its admin prompt) to set or remove GdiIcmGammaRange.
fn set_limit_lifted(lift: bool) -> Result<(), String> {
    let params = if lift {
        format!(r#"add "HKLM\{ICM_KEY}" /v GdiIcmGammaRange /t REG_DWORD /d 256 /f"#)
    } else {
        format!(r#"delete "HKLM\{ICM_KEY}" /v GdiIcmGammaRange /f"#)
    };
    let r = unsafe { ShellExecuteW(0, wide("runas").as_ptr(), wide("reg.exe").as_ptr(), wide(&params).as_ptr(), null(), 0) };
    if r > 32 { Ok(()) } else { Err("Admin permission wasn't given, so the Windows limit is unchanged.".into()) }
}

fn ramp_of(v: &Settings) -> Ramp {
    std::array::from_fn(|ch| curve(v[ch][0], v[ch][1], v[ch][2]))
}

/// More than 1/256 off anywhere means something else replaced our ramp.
fn ramp_differs(a: &Ramp, b: &Ramp) -> bool {
    a.iter().flatten().zip(b.iter().flatten()).any(|(x, y)| x.abs_diff(*y) > 256)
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

/// (keep applied?, settings per display), shared between the window and the watcher thread.
type Shared = Arc<Mutex<(bool, Vec<Settings>)>>;

/// Games in exclusive fullscreen reset the gamma ramp when they switch display mode.
/// Every second, put back any display whose settings were changed from the defaults.
// ponytail: 1 s polling, a few cheap GDI calls per display; an event hook would need far more code
fn keep_applied(displays: Vec<DisplayDevice>, shared: Shared) {
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let (on, vals) = shared.lock().unwrap().clone();
        if !on { continue }
        for (d, v) in displays.iter().zip(&vals) {
            if *v == [DEFAULT; 3] { continue } // untouched displays are left alone
            if current_ramp(d).is_some_and(|have| ramp_differs(&have, &ramp_of(v))) {
                let _ = apply_all(d, v); // rejected? try again next second
            }
        }
    }
}

struct Gui {
    keep: bool,
    shared: Shared,
    displays: Vec<Monitor>,
    sel: usize,
    channel: usize,      // index into CHANNELS
    vals: Vec<Settings>, // per display
    profiles: Vec<Profile>,
    new_name: String,
    error: String,
}

fn section<R>(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new().fill(Color32::from_gray(30)).corner_radius(10).inner_margin(14).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).strong().size(15.0).color(ACCENT));
        ui.add_space(6.0);
        add(ui)
    }).inner
}

/// Clickable monitor icon with the maker's name on the screen.
fn monitor_card(ui: &mut Ui, m: &Monitor, label: &str, selected: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(150.0, 135.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    let bg = if selected { ACCENT.gamma_multiply(0.15) } else if resp.hovered() { Color32::from_gray(42) } else { Color32::TRANSPARENT };
    p.rect_filled(rect, 10.0, bg);
    if selected { p.rect_stroke(rect, 10.0, Stroke::new(1.5, ACCENT), StrokeKind::Inside); }

    let top = rect.center_top();
    let bezel = Rect::from_center_size(top + vec2(0.0, 42.0), vec2(104.0, 62.0));
    p.rect_filled(bezel, 5.0, Color32::from_gray(15));
    let screen = bezel.shrink(4.0);
    p.rect_filled(screen, 2.0, if selected { Color32::from_rgb(30, 62, 36) } else { Color32::from_rgb(30, 42, 62) });
    let name = if m.brand.is_empty() { "?" } else { m.brand.as_str() };
    p.text(screen.center(), Align2::CENTER_CENTER, name, FontId::proportional(18.0), Color32::WHITE);
    p.rect_filled(Rect::from_center_size(top + vec2(0.0, 78.0), vec2(12.0, 10.0)), 0.0, Color32::from_gray(70));
    p.rect_filled(Rect::from_center_size(top + vec2(0.0, 84.0), vec2(46.0, 4.0)), 2.0, Color32::from_gray(70));

    let text = if selected { ACCENT } else { Color32::from_gray(225) };
    p.text(top + vec2(0.0, 103.0), Align2::CENTER_CENTER, format!("{} {}", m.brand, m.model).trim(), FontId::proportional(14.0), text);
    p.text(top + vec2(0.0, 121.0), Align2::CENTER_CENTER, label, FontId::proportional(12.0), Color32::from_gray(140));
    resp.clicked()
}

impl eframe::App for Gui {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        // vals only ever hold what Windows accepted (rejections snap back), so the watcher enforces real settings
        *self.shared.lock().unwrap() = (self.keep, self.vals.clone());
        egui::CentralPanel::default().frame(Frame::new().fill(Color32::from_gray(20)).inner_margin(18)).show(ui, |ui| {
          egui::ScrollArea::vertical().show(ui, |ui| {
            ui.label(RichText::new("Adjust Desktop Colour Settings").size(24.0).strong().color(Color32::WHITE));
            ui.label(RichText::new("Brightness, contrast and gamma for each display").color(Color32::from_gray(140)));
            if !self.error.is_empty() {
                ui.add_space(8.0);
                Frame::new().fill(Color32::from_rgb(70, 28, 26)).corner_radius(8).inner_margin(10).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.colored_label(Color32::from_rgb(255, 170, 160), &self.error);
                });
            }
            ui.add_space(12.0);

            let n = self.displays.len();
            section(ui, "1   Select a display", |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (i, m) in self.displays.iter().enumerate() {
                        if monitor_card(ui, m, &format!("{} of {n}", i + 1), self.sel == i) { self.sel = i }
                    }
                });
            });
            ui.add_space(10.0);

            let targets: Vec<usize> = if self.channel == 0 { vec![0, 1, 2] } else { vec![self.channel - 1] };
            let mut v = self.vals[self.sel][targets[0]]; // "All" shows red's values
            let mut changed = false;
            let mut reset = false;
            let mut lift = None;
            let limit = gamma_limit();
            // Each slider stops where Windows would start rejecting, given the other two.
            let ranges: [(f64, f64); 3] = std::array::from_fn(|k| slider_range(v, k, limit));
            section(ui, "2   Colour enhancements", |ui| {
                egui::Grid::new("adjust").num_columns(3).spacing([24.0, 12.0]).show(ui, |ui| {
                    ui.label("Colour channel");
                    ComboBox::from_id_salt("channel").width(170.0).selected_text(CHANNELS[self.channel]).show_ui(ui, |ui| {
                        for (i, name) in CHANNELS.iter().enumerate() { ui.selectable_value(&mut self.channel, i, *name); }
                    });
                    ui.end_row();
                    for (k, name) in ["Brightness", "Contrast", "Gamma"].into_iter().enumerate() {
                        let (lo, hi, unit, dec) = SLIDERS[k];
                        ui.label(name);
                        let slider = Slider::new(&mut v[k], lo..=hi).suffix(unit).fixed_decimals(dec);
                        if ui.add(slider).changed() {
                            v[k] = v[k].clamp(ranges[k].0, ranges[k].1);
                            changed = true;
                        }
                        let (a, b) = ranges[k];
                        if a > lo + 1e-6 || b < hi - 1e-6 {
                            ui.label(RichText::new(format!("Windows limit {a:.dec$}–{b:.dec$}{unit}")).color(Color32::from_gray(130)).size(12.5))
                                .on_hover_text("Windows blocks values past this point. Remove the limit below to go further.");
                        }
                        ui.end_row();
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let grey = |t: &str| RichText::new(t).color(Color32::from_gray(130)).size(12.5);
                    if limit >= 256 {
                        ui.label(grey("Windows limit is off. If extreme values are still blocked, restart Windows."));
                        if ui.button("Restore limit").on_hover_text("Asks for admin permission, then removes GdiIcmGammaRange.").clicked() { lift = Some(false) }
                    } else {
                        ui.label(grey("Windows stops extreme values."));
                        if ui.button("Remove limit (admin)")
                            .on_hover_text("Asks for admin permission, then sets GdiIcmGammaRange = 256. Any app can then push your \
                                            screen to extremes (even fully black). May need a Windows restart to take effect.")
                            .clicked() { lift = Some(true) }
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    reset = ui.button("Restore Defaults").clicked();
                    ui.add_space(12.0);
                    ui.checkbox(&mut self.keep, "Keep applied")
                        .on_hover_text("Puts your settings back if a fullscreen game resets them. Works while ColorTune is open (minimised is fine).");
                });
            });
            ui.add_space(10.0);

            let (mut save, mut load, mut delete) = (None, None, None);
            section(ui, "3   Profiles", |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.new_name).hint_text("Profile name").desired_width(240.0));
                    let name = self.new_name.trim().replace(['\t', '\n', '\r'], " ");
                    if ui.add_enabled(!name.is_empty(), egui::Button::new("Save current")).clicked() { save = Some(name) }
                });
                ui.label(RichText::new("Saves the selected display's settings, all channels").color(Color32::from_gray(130)).size(12.5));
                ui.add_space(6.0);
                if self.profiles.is_empty() {
                    ui.label(RichText::new("No profiles yet").color(Color32::from_gray(130)));
                }
                egui::Grid::new("profiles").num_columns(3).spacing([12.0, 6.0]).min_col_width(0.0).show(ui, |ui| {
                    for (i, (name, _)) in self.profiles.iter().enumerate() {
                        ui.add_sized([260.0, 20.0], egui::Label::new(RichText::new(name).strong()).truncate());
                        if ui.button("Apply").clicked() { load = Some(i) }
                        if ui.button("Delete").clicked() { delete = Some(i) }
                        ui.end_row();
                    }
                });
            });

            let display = &self.displays[self.sel].dev;
            let before = self.vals[self.sel];
            let result = if reset {
                self.vals[self.sel] = [DEFAULT; 3];
                Some(apply_all(display, &self.vals[self.sel]))
            } else if changed {
                for &t in &targets { self.vals[self.sel][t] = v }
                Some(apply(display, &targets, curve(v[0], v[1], v[2])).map_err(String::from))
            } else if let Some(i) = load {
                self.vals[self.sel] = self.profiles[i].1;
                Some(apply_all(display, &self.vals[self.sel]))
            } else if let Some(name) = save {
                let entry = (name, self.vals[self.sel]);
                match self.profiles.iter_mut().find(|p| p.0 == entry.0) {
                    Some(p) => *p = entry,
                    None => self.profiles.push(entry),
                }
                self.new_name.clear();
                Some(save_profiles(&self.profiles))
            } else if let Some(i) = delete {
                self.profiles.remove(i);
                Some(save_profiles(&self.profiles))
            } else if let Some(on) = lift {
                Some(set_limit_lifted(on))
            } else {
                None
            };
            // the elevated reg.exe finishes in the background; re-read the limit shortly after
            ui.ctx().request_repaint_after(Duration::from_secs(1));
            if let Some(r) = result {
                // Rejected: snap the sliders back to what's really on screen, so they never show (or save) values Windows refused.
                if r.is_err() { self.vals[self.sel] = before }
                self.error = r.err().unwrap_or_default();
                ui.ctx().request_repaint(); // the message is drawn at the top, so show it on the next frame
            }
          });
        });
    }
}

fn main() {
    let mut args = env::args().skip(1);
    let cmd = args.next().unwrap_or_default();
    let list = displays();

    if cmd.is_empty() {
        if list.is_empty() { fail("no displays found") }
        let shared: Shared = Arc::new(Mutex::new((true, vec![[DEFAULT; 3]; list.len()])));
        let (devs, s) = (list.iter().map(|m| m.dev.clone()).collect(), shared.clone());
        std::thread::spawn(move || keep_applied(devs, s));
        let gui = Gui {
            keep: true, shared,
            vals: vec![[DEFAULT; 3]; list.len()], displays: list, sel: 0, channel: 0,
            profiles: load_profiles(), new_name: String::new(), error: String::new(),
        };
        let opts = eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([600.0, 720.0])
                .with_icon(Arc::new(egui::IconData { rgba: icon::icon_rgba(64), width: 64, height: 64 })),
            ..Default::default()
        };
        eframe::run_native("ColorTune", opts, Box::new(|cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            cc.egui_ctx.all_styles_mut(|s| {
                s.spacing.slider_width = 280.0;
                s.spacing.button_padding = vec2(12.0, 6.0);
                s.visuals.selection.bg_fill = ACCENT;
                s.visuals.slider_trailing_fill = true;
                for (_, f) in s.text_styles.iter_mut() { f.size += 1.5 }
            });
            Ok(Box::new(gui))
        }))
        .unwrap_or_else(|e| fail(&e.to_string()));
        return;
    }

    unsafe { AttachConsole(u32::MAX) }; // ATTACH_PARENT_PROCESS, so CLI output shows in the terminal
    if cmd == "list" {
        for (i, m) in list.iter().enumerate() {
            println!("{}: {} {} ({})", i + 1, m.brand, m.model, wstr(&m.dev.name));
        }
        return;
    }
    if cmd != "set" && cmd != "reset" && cmd != "apply" { fail(USAGE) }

    let profile = (cmd == "apply").then(|| {
        let name = args.next().unwrap_or_else(|| fail(USAGE));
        load_profiles().into_iter().find(|p| p.0 == name).unwrap_or_else(|| fail(&format!("no profile named \"{name}\"")))
    });
    let n: usize = arg(args.next(), 1, list.len().max(1), "display");
    let display = list.get(n - 1).map(|m| &m.dev).unwrap_or_else(|| fail("no displays found"));
    if let Some((name, v)) = profile {
        apply_all(display, &v).unwrap_or_else(|e| fail(&e));
        println!("display {n}: applied profile \"{name}\"");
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
    apply(display, &channels, curve(b, c, g)).unwrap_or_else(|e| fail(e));
    println!("display {n}: brightness {b}%, contrast {c}%, gamma {g:.2}");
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
fn detects_reset_ramp_but_not_rounding() {
    let mine = ramp_of(&[[60.0, 50.0, 1.4]; 3]);
    let reset = ramp_of(&[DEFAULT; 3]);
    assert!(ramp_differs(&mine, &reset));
    let mut rounded = mine;
    rounded[1][100] = rounded[1][100].saturating_add(200); // driver rounding on read-back
    assert!(!ramp_differs(&mine, &rounded));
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
