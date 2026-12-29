// The handful of Windows functions and structs ColorTune needs, declared by hand to avoid a big bindings crate.

#[repr(C)]
#[derive(Clone)]
pub struct DisplayDevice { pub cb: u32, pub name: [u16; 32], pub string: [u16; 128], pub flags: u32, pub id: [u16; 128], pub key: [u16; 128] }

/// DEVMODEW, display variant of the union.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DevMode {
    pub device: [u16; 32], pub spec: u16, pub driver: u16, pub size: u16, pub extra: u16, pub fields: u32,
    pub x: i32, pub y: i32, pub orientation: u32, pub fixed_output: u32,
    pub printer: [u16; 5], pub form: [u16; 32], pub log_pixels: u16,
    pub bpp: u32, pub width: u32, pub height: u32, pub flags: u32, pub hz: u32, pub rest: [u32; 8],
}

/// PROCESSENTRY32W
#[repr(C)]
pub struct ProcessEntry {
    pub size: u32, pub usage: u32, pub pid: u32, pub heap: usize, pub module: u32, pub threads: u32,
    pub parent: u32, pub priority: i32, pub flags: u32, pub exe: [u16; 260],
}

#[repr(C)]
pub struct Msg { pub hwnd: isize, pub message: u32, pub wparam: usize, pub lparam: isize, pub time: u32, pub x: i32, pub y: i32 }

pub type Ramp = [[u16; 256]; 3];

#[link(name = "user32")]
extern "system" {
    pub fn EnumDisplayDevicesW(dev: *const u16, i: u32, dd: *mut DisplayDevice, flags: u32) -> i32;
    pub fn EnumDisplaySettingsExW(dev: *const u16, mode: u32, dm: *mut DevMode, flags: u32) -> i32;
    pub fn ChangeDisplaySettingsExW(dev: *const u16, dm: *const DevMode, hwnd: isize, flags: u32, param: *const u8) -> i32;
    pub fn RegisterHotKey(hwnd: isize, id: i32, mods: u32, vk: u32) -> i32;
    pub fn UnregisterHotKey(hwnd: isize, id: i32) -> i32;
    pub fn GetMessageW(msg: *mut Msg, hwnd: isize, lo: u32, hi: u32) -> i32;
    pub fn PeekMessageW(msg: *mut Msg, hwnd: isize, lo: u32, hi: u32, remove: u32) -> i32;
    pub fn PostThreadMessageW(thread: u32, msg: u32, w: usize, l: isize) -> i32;
    pub fn GetAsyncKeyState(vk: i32) -> i16;
    pub fn VkKeyScanW(c: u16) -> i16;
    pub fn FindWindowW(class: *const u16, title: *const u16) -> isize;
    pub fn IsIconic(hwnd: isize) -> i32;
    pub fn ShowWindow(hwnd: isize, cmd: i32) -> i32;
    pub fn SetForegroundWindow(hwnd: isize) -> i32;
    pub fn EnumWindows(f: unsafe extern "system" fn(isize, isize) -> i32, param: isize) -> i32;
    pub fn IsWindowVisible(hwnd: isize) -> i32;
    pub fn GetWindowTextLengthW(hwnd: isize) -> i32;
    pub fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
}
#[link(name = "gdi32")]
extern "system" {
    pub fn CreateDCW(drv: *const u16, dev: *const u16, out: *const u16, init: *const u8) -> isize;
    pub fn DeleteDC(dc: isize) -> i32;
    pub fn GetDeviceGammaRamp(dc: isize, ramp: *mut Ramp) -> i32;
    pub fn SetDeviceGammaRamp(dc: isize, ramp: *const Ramp) -> i32;
}
#[link(name = "advapi32")]
extern "system" {
    pub fn RegGetValueW(key: isize, sub: *const u16, val: *const u16, flags: u32, ty: *mut u32, data: *mut u8, len: *mut u32) -> i32;
}
#[link(name = "shell32")]
extern "system" {
    pub fn ShellExecuteW(hwnd: isize, op: *const u16, file: *const u16, params: *const u16, dir: *const u16, show: i32) -> isize;
}
#[link(name = "kernel32")]
extern "system" {
    pub fn AttachConsole(pid: u32) -> i32;
    pub fn GetCurrentThreadId() -> u32;
    pub fn CreateMutexW(attrs: *const u8, owner: i32, name: *const u16) -> isize;
    pub fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
    pub fn Process32FirstW(snap: isize, e: *mut ProcessEntry) -> i32;
    pub fn Process32NextW(snap: isize, e: *mut ProcessEntry) -> i32;
    pub fn CloseHandle(h: isize) -> i32;
    pub fn GetSystemDirectoryW(buf: *mut u16, len: u32) -> u32;
}
