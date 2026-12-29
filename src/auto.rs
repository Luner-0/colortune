// Everything that picks a profile without a click in the window: global hotkeys and per-game rules,
// plus settings.txt, where they and the Keep applied switch are stored.
use crate::{curve, read_file, wide, win::*, wstr, Look, Monitor, Profile, Ramp, Settings};
use std::collections::{HashMap, HashSet};

/// A target is a monitor id, or one of these.
pub const ALL: &str = "all";
pub const MAIN: &str = "main";

pub fn is_target(on: &str, m: &Monitor) -> bool {
    on == ALL || (on == MAIN && m.primary) || on == m.id
}

// ---- settings.txt ----

#[derive(Clone, PartialEq, Debug)]
pub struct Hotkey { pub chord: Chord, pub on: String, pub profile: String }

#[derive(Clone, PartialEq, Debug)]
pub struct Game { pub exe: String, pub on: String, pub profile: String }

/// `other` holds lines we don't understand (a newer version's, say), so saving doesn't drop them.
#[derive(Clone, PartialEq, Debug)]
pub struct Config { pub keep: bool, pub hotkeys: Vec<Hotkey>, pub games: Vec<Game>, pub other: Vec<String> }

impl Default for Config {
    fn default() -> Self { Config { keep: true, hotkeys: vec![], games: vec![], other: vec![] } }
}

/// One setting per line, fields separated by tabs. Profile names never contain tabs.
pub fn parse_config(s: &str) -> Config {
    let mut c = Config::default();
    for l in s.lines().filter(|l| !l.trim().is_empty()) {
        match l.split('\t').collect::<Vec<_>>()[..] {
            ["keep", "on"] => c.keep = true,
            ["keep", "off"] => c.keep = false,
            ["hotkey", keys, on, profile] if Chord::parse(keys).is_some() => {
                c.hotkeys.push(Hotkey { chord: Chord::parse(keys).unwrap(), on: on.into(), profile: profile.into() })
            }
            ["game", exe, on, profile] if !exe.is_empty() => c.games.push(Game { exe: exe.to_lowercase(), on: on.into(), profile: profile.into() }),
            _ => c.other.push(l.into()),
        }
    }
    c
}

pub fn format_config(c: &Config) -> String {
    let mut s = format!("keep\t{}\n", if c.keep { "on" } else { "off" });
    for h in &c.hotkeys { s += &format!("hotkey\t{}\t{}\t{}\n", h.chord, h.on, h.profile) }
    for g in &c.games { s += &format!("game\t{}\t{}\t{}\n", g.exe, g.on, g.profile) }
    for l in &c.other { s += &format!("{l}\n") }
    s
}

/// Err means the file is there but couldn't be read, so nothing may be saved over it.
pub fn load_config(path: &std::path::Path) -> Result<Config, String> {
    match read_file(path) {
        Ok(text) => Ok(text.map_or_else(Config::default, |t| parse_config(&t))),
        Err(e) => Err(format!("Couldn't read your settings ({e}). Hotkeys and games are off, and changes to them aren't saved. Reopen ColorTune to try again.")),
    }
}

// ---- hotkeys ----

const ALT: u32 = 1; // MOD_ALT, MOD_CONTROL, MOD_SHIFT
const CTRL: u32 = 2;
const SHIFT: u32 = 4;
const NAMED: [(&str, u32); 11] = [
    ("Pause", 0x13), ("PageUp", 0x21), ("PageDown", 0x22), ("End", 0x23), ("Home", 0x24), ("Left", 0x25),
    ("Up", 0x26), ("Right", 0x27), ("Down", 0x28), ("Insert", 0x2D), ("Delete", 0x2E),
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Chord { pub mods: u32, pub vk: u32 }

fn key_name(vk: u32) -> Option<String> {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => Some((vk as u8 as char).to_string()),
        0x60..=0x69 => Some(format!("Num{}", vk - 0x60)),
        0x70..=0x87 => Some(format!("F{}", vk - 0x6F)),
        _ => NAMED.iter().find(|k| k.1 == vk).map(|k| k.0.to_string()),
    }
}

impl std::fmt::Display for Chord {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        for (m, name) in [(CTRL, "Ctrl+"), (ALT, "Alt+"), (SHIFT, "Shift+")] {
            if self.mods & m != 0 { f.write_str(name)? }
        }
        f.write_str(&key_name(self.vk).unwrap_or_default())
    }
}

impl Chord {
    pub fn parse(s: &str) -> Option<Chord> {
        let mut parts: Vec<&str> = s.split('+').collect();
        let key = parts.pop()?;
        let vk = (1..=0xFE).find(|&vk| key_name(vk).is_some_and(|n| n.eq_ignore_ascii_case(key)))?;
        let mut mods = 0;
        for p in parts {
            mods |= match p.to_ascii_lowercase().as_str() { "ctrl" => CTRL, "alt" => ALT, "shift" => SHIFT, _ => return None };
        }
        Some(Chord { mods, vk })
    }

    /// A hotkey is taken away from every other program, so keep to ones that aren't needed for typing or basics like copying.
    pub fn check(self) -> Result<(), String> {
        let function_key = (0x70..=0x87).contains(&self.vk);
        if (function_key && self.mods == ALT && self.vk == 0x73) || (self.vk == 0x2E && self.mods & (CTRL | ALT) == CTRL | ALT) {
            return Err(format!("Windows itself uses {self}. Choose another hotkey."));
        }
        if function_key && self.mods == 0 && self.vk == 0x7B { return Err("Windows reserves F12. Choose another hotkey.".into()) }
        if !function_key && self.mods.count_ones() < 2 {
            return Err("Use a function key (F1 to F24), or hold two of Ctrl, Alt and Shift with another key.".into());
        }
        if let Some(c) = self.types() { return Err(format!("{self} types {c} on your keyboard. Choose another hotkey.")) }
        Ok(())
    }

    /// The character AltGr gives with this key: Windows treats AltGr as Ctrl+Alt, so a hotkey would swallow it.
    fn types(self) -> Option<char> {
        if self.mods & (CTRL | ALT) != CTRL | ALT { return None }
        let want = (((self.mods & SHIFT != 0) as i16 | 6) << 8) | self.vk as i16; // VkKeyScan: 1 shift, 2 ctrl, 4 alt
        (0x21u16..0x2200).find(|&c| unsafe { VkKeyScanW(c) } == want).and_then(|c| char::from_u32(c as u32))
    }
}

pub fn key_down(vk: u32) -> bool { unsafe { GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0 } }

/// The hotkey being held down right now. Asks Windows directly: the window toolkit turns some combinations (Ctrl+C)
/// into other events. A tap too short to be seen is ignored, since by then its Ctrl or Shift may be up already.
pub fn pressed_chord() -> Option<Chord> {
    let vk = (1..=0xFE).find(|&vk| key_name(vk).is_some() && key_down(vk))?;
    let mods = [(0x12, ALT), (0x11, CTRL), (0x10, SHIFT)].iter().filter(|k| key_down(k.0)).map(|k| k.1).sum();
    Some(Chord { mods, vk })
}

// ---- games ----

/// Accepts what people paste: a full path, quotes, or the name without ".exe".
pub fn exe_name(s: &str) -> Option<String> {
    let s = s.trim().trim_matches('"').rsplit(['\\', '/']).next()?.trim().replace('\t', " ").to_lowercase();
    if s.is_empty() { return None }
    Some(if s.ends_with(".exe") { s } else { s + ".exe" })
}

/// (process id, lower-case exe name) of everything running. Only lists names, never opens a process.
fn processes() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(2, 0); // TH32CS_SNAPPROCESS
        if snap == -1 { return out }
        let mut e: ProcessEntry = std::mem::zeroed();
        e.size = std::mem::size_of::<ProcessEntry>() as u32;
        let mut more = Process32FirstW(snap, &mut e);
        while more != 0 {
            out.push((e.pid, wstr(&e.exe).to_lowercase()));
            more = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    out
}

/// None if Windows couldn't say, which must not look like every game closing at once.
pub fn running() -> Option<HashSet<String>> {
    let p = processes();
    (!p.is_empty()).then(|| p.into_iter().map(|p| p.1).collect())
}

/// Running programs with a window, to pick a game from.
pub fn windowed_apps() -> Vec<String> {
    unsafe extern "system" fn each(hwnd: isize, param: isize) -> i32 {
        let (out, mut pid) = (param as *mut HashSet<u32>, 0);
        if IsWindowVisible(hwnd) != 0 && GetWindowTextLengthW(hwnd) > 0 {
            GetWindowThreadProcessId(hwnd, &mut pid);
            (*out).insert(pid);
        }
        1
    }
    let mut pids: HashSet<u32> = HashSet::new();
    unsafe { EnumWindows(each, &raw mut pids as isize) };
    pids.remove(&std::process::id());
    let mut names: Vec<String> = processes().into_iter().filter(|p| pids.contains(&p.0) && p.1 != "explorer.exe").map(|p| p.1).collect();
    names.sort();
    names.dedup();
    names
}

/// A game's profile on one display, and what to go back to.
#[derive(Clone)]
pub struct Active {
    pub rule: Game,
    pub before: Look,
    pub ramp: Option<Ramp>, // what was on screen before, for channels the sliders can't express
    pub set: Settings,      // what the display had after the profile was applied; if it's different later, the user changed it
}

impl Active {
    /// Curves that bring back the colours from before the game.
    pub fn undo(&self) -> Vec<(usize, [u16; 256])> {
        (0..3).filter_map(|ch| {
            let v = self.before.vals[ch];
            if self.before.known[ch] { Some((ch, curve(v[0], v[1], v[2]))) } else { self.ramp.map(|r| (ch, r[ch])) }
        }).collect()
    }
}

#[derive(Default)]
pub struct Games {
    running: Vec<String>, // games with a rule, in the order they started
    pub active: HashMap<String, Active>, // by monitor id
}

impl Games {
    pub fn update(&mut self, now: &HashSet<String>, rules: &[Game]) {
        self.running.retain(|e| now.contains(e) && rules.iter().any(|r| r.exe == *e));
        for r in rules {
            if now.contains(&r.exe) && !self.running.contains(&r.exe) { self.running.push(r.exe.clone()) }
        }
    }

    /// The rule that should be in effect on a display: the game started last wins.
    pub fn wanted<'a>(&self, rules: &'a [Game], profiles: &[Profile], m: &Monitor) -> Option<&'a Game> {
        self.running.iter().rev().find_map(|e| {
            rules.iter().rev().find(|r| r.exe == *e && is_target(&r.on, m) && profiles.iter().any(|p| p.0 == r.profile))
        })
    }
}

/// Keeps a second ColorTune window from fighting the first over hotkeys and games: brings the open one forward instead.
/// True if there was one.
pub fn already_open() -> bool {
    unsafe {
        let mutex = CreateMutexW(std::ptr::null(), 0, wide(r"Local\ColorTune.window").as_ptr()); // held until we exit
        if mutex == 0 || std::io::Error::last_os_error().raw_os_error() != Some(183) { return false } // ERROR_ALREADY_EXISTS
        // The class name keeps this from finding an Explorer window of a folder called ColorTune.
        let hwnd = FindWindowW(wide("Window Class").as_ptr(), wide("ColorTune").as_ptr());
        if hwnd != 0 {
            if IsIconic(hwnd) != 0 { ShowWindow(hwnd, 9); } // SW_RESTORE
            SetForegroundWindow(hwnd);
        }
    }
    true
}

#[test]
fn settings_round_trip_and_keep_unknown_lines() {
    let c = Config {
        keep: false,
        hotkeys: vec![Hotkey { chord: Chord { mods: CTRL | SHIFT, vk: 0x4E }, on: ALL.into(), profile: "Night mode".into() }],
        games: vec![Game { exe: "cs2.exe".into(), on: r"\\?\DISPLAY#AOC2704#5&1a2b".into(), profile: "Bright".into() }],
        other: vec!["theme\tlight".into()],
    };
    assert_eq!(parse_config(&format_config(&c)), c);
    assert_eq!(parse_config(""), Config::default());
    assert!(Config::default().keep);
    assert_eq!(parse_config("hotkey\tCtrl+Nope\tall\tX\n").other.len(), 1);
}

#[test]
fn hotkeys_have_names_and_sane_limits() {
    for s in ["Ctrl+Alt+F1", "F13", "Ctrl+Shift+N", "Alt+Shift+Num5", "Ctrl+Alt+Shift+PageDown", "Ctrl+Shift+0"] {
        assert_eq!(Chord::parse(s).unwrap().to_string(), s);
    }
    assert_eq!(Chord::parse("ctrl+f2"), Some(Chord { mods: CTRL, vk: 0x71 }));
    assert_eq!((Chord::parse("Ctrl+"), Chord::parse("Win+A"), Chord::parse("")), (None, None, None));
    let ok = |s| Chord::parse(s).unwrap().check().is_ok();
    assert!(ok("F5") && ok("Ctrl+F12") && ok("Ctrl+Shift+N") && ok("Ctrl+Alt+F4"));
    assert!(!ok("A") && !ok("Ctrl+C") && !ok("Shift+A") && !ok("Alt+F4") && !ok("F12") && !ok("Ctrl+Alt+Delete"));
}

#[test]
fn process_entry_matches_the_windows_layout() {
    assert_eq!(std::mem::size_of::<ProcessEntry>(), if cfg!(target_pointer_width = "64") { 568 } else { 556 });
    let me = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().to_lowercase();
    assert!(running().unwrap().contains(&me));
}

#[test]
fn game_names_are_cleaned_up() {
    for s in ["cs2.exe", " CS2 ", r#""C:\Games\CS2.exe""#, "D:/x/cs2.exe"] { assert_eq!(exe_name(s).as_deref(), Some("cs2.exe")) }
    assert_eq!((exe_name("  "), exe_name(r"C:\Games\")), (None, None));
}

#[test]
fn the_game_started_last_wins_on_its_display() {
    let m = |id: &str, primary| Monitor { dev: unsafe { std::mem::zeroed() }, id: id.into(), brand: String::new(), model: String::new(), primary };
    let (a, b) = (m("a", true), m("b", false));
    let game = |exe: &str, on: &str, p: &str| Game { exe: exe.into(), on: on.into(), profile: p.into() };
    let rules = [game("one.exe", ALL, "P"), game("two.exe", MAIN, "Q"), game("one.exe", "b", "Q"), game("three.exe", ALL, "deleted")];
    let profiles = ["P", "Q"].map(|n| (n.to_string(), [crate::DEFAULT; 3]));
    let set = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<HashSet<_>>();
    let mut g = Games::default();
    assert!(g.wanted(&rules, &profiles, &a).is_none());
    g.update(&set(&["two.exe", "other.exe"]), &rules);
    assert_eq!(g.wanted(&rules, &profiles, &a), Some(&rules[1]));
    assert_eq!(g.wanted(&rules, &profiles, &b), None);
    g.update(&set(&["one.exe", "two.exe", "three.exe"]), &rules);
    assert_eq!(g.wanted(&rules, &profiles, &a), Some(&rules[0])); // three has no profile, one started after two
    assert_eq!(g.wanted(&rules, &profiles, &b), Some(&rules[2])); // the later rule for the same game is the more specific one
    g.update(&set(&["two.exe"]), &rules);
    assert_eq!(g.wanted(&rules, &profiles, &a), Some(&rules[1]));
    g.update(&set(&[]), &rules);
    assert_eq!(g.wanted(&rules, &profiles, &a), None);
}

#[test]
fn leaving_a_game_restores_curves_the_sliders_cannot_express() {
    let odd: [u16; 256] = std::array::from_fn(|i| (i * i) as u16);
    let before = Look { vals: [[60.0, 50.0, 1.0]; 3], known: [true, false, true], owned: false };
    let mut a = Active { rule: Game { exe: "x".into(), on: ALL.into(), profile: "P".into() }, before, ramp: Some([odd; 3]), set: [crate::DEFAULT; 3] };
    let u = a.undo();
    assert!(u[0] == (0, curve(60.0, 50.0, 1.0)) && u[1] == (1, odd) && u.len() == 3);
    a.ramp = None; // couldn't be read: leave that channel alone rather than guess
    assert_eq!(a.undo().iter().map(|c| c.0).collect::<Vec<_>>(), [0, 2]);
}
