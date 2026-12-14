//! The renderer and the start-up fallback.
//!
//! RustPy draws with OpenGL 2.0 or later (glow). When the GPU's OpenGL context
//! cannot be created at startup, the IDE starts once more with a fallback
//! renderer: software OpenGL (Mesa llvmpipe, or the system's software renderer
//! on macOS) on Linux and macOS, and Direct3D 12 through wgpu on Windows, where
//! software OpenGL is not part of the system. Direct3D 12 uses the GPU when its
//! driver offers it and WARP, Windows' own software rasteriser, otherwise, so a
//! virtual machine, a Remote Desktop session or the Microsoft Basic Display
//! Adapter still gets a window. On Windows a start-up check reads the OpenGL
//! version first, so a system without OpenGL 2.0 starts with Direct3D 12 at
//! once, in the same process. `--software-rendering` and Settings ›
//! Appearance › "Use software rendering" choose the CPU path directly (WARP on
//! Windows). winit allows a single event loop per process, so the retry starts
//! this program again with the same arguments and a guard variable that stops a
//! second retry. When the fallback fails as well, the start-up failure message
//! says what is missing; on Windows, which has no console for a windowed
//! program, it is also shown in a message box.

use std::ffi::OsString;

/// Set in the restarted process: the retry already happened (holds the reason).
pub(super) const RETRY_GUARD_ENV: &str = "RUSTPY_SOFTWARE_RENDERING_RETRY";

/// Set to any value: report a start-up failure on stderr and in the log only,
/// without the Windows message box (for unattended runs).
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) const NO_ERROR_DIALOG_ENV: &str = "RUSTPY_NO_ERROR_DIALOG";

/// Whether this build has the Direct3D 12 fallback renderer.
pub(super) const DIRECT3D: bool = cfg!(windows);

/// Why the IDE does not draw with the GPU's OpenGL driver (shown in a
/// notification after startup).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SoftwareReason {
    /// `--software-rendering`.
    Flag,
    /// Settings › Appearance › Use software rendering.
    Setting,
    /// The GPU context failed in the first process; its error.
    Fallback(String),
}

impl SoftwareReason {
    /// The notification title.
    pub(crate) fn title(&self) -> &'static str {
        self.title_for(DIRECT3D)
    }

    fn title_for(&self, direct3d: bool) -> &'static str {
        match self {
            SoftwareReason::Fallback(_) if direct3d => "Direct3D rendering is active",
            _ => "Software rendering is active",
        }
    }

    /// The notification body.
    pub(crate) fn message(&self) -> String {
        self.message_for(DIRECT3D)
    }

    fn message_for(&self, direct3d: bool) -> String {
        let how = match self {
            SoftwareReason::Flag => "it was requested with --software-rendering".to_string(),
            SoftwareReason::Setting => {
                "Settings › Appearance › Use software rendering is on".to_string()
            }
            SoftwareReason::Fallback(error) if direct3d => {
                return format!(
                    "RustPy draws with Direct3D 12 instead of OpenGL because the graphics driver \
                     could not create an OpenGL 2.0 context ({error}). Without a Direct3D 12 \
                     graphics driver this uses WARP, Windows' software renderer, so scrolling and \
                     animations may be slower; install or update the graphics driver to draw \
                     with OpenGL again."
                );
            }
            SoftwareReason::Fallback(error) => {
                format!("the graphics driver could not create an OpenGL context ({error})")
            }
        };
        let cpu = if direct3d {
            "the CPU (WARP, Windows' software renderer)"
        } else {
            "the CPU"
        };
        format!(
            "RustPy draws with {cpu} because {how}. Scrolling and animations may be slower; \
             update the graphics driver, then turn Use software rendering off and restart."
        )
    }
}

/// The renderer of this process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RenderMode {
    Hardware,
    Software(SoftwareReason),
}

/// What draws the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Backend {
    /// OpenGL 2.0+ through glow; `software`: a CPU implementation.
    OpenGl { software: bool },
    /// Windows: Direct3D 12 through wgpu; `warp_only`: only WARP, the CPU adapter.
    Direct3d { warp_only: bool },
}

impl RenderMode {
    /// The mode for the command-line flag, the setting and the environment
    /// (`env` reads a variable; injected by tests).
    pub(super) fn select(
        flag: bool,
        setting: bool,
        env: impl Fn(&str) -> Option<OsString>,
    ) -> RenderMode {
        if let Some(reason) = env(RETRY_GUARD_ENV) {
            let reason = reason.to_string_lossy().trim().to_string();
            return RenderMode::Software(SoftwareReason::Fallback(if reason.is_empty() {
                "unknown error".into()
            } else {
                reason
            }));
        }
        if flag {
            RenderMode::Software(SoftwareReason::Flag)
        } else if setting {
            RenderMode::Software(SoftwareReason::Setting)
        } else {
            RenderMode::Hardware
        }
    }

    pub(super) fn software_reason(&self) -> Option<&SoftwareReason> {
        match self {
            RenderMode::Hardware => None,
            RenderMode::Software(reason) => Some(reason),
        }
    }

    /// The backend for this mode in a build with (`direct3d`) or without the
    /// Direct3D 12 renderer. After an OpenGL failure any Direct3D 12 adapter
    /// may draw (the GPU's first); software rendering asks for WARP.
    pub(super) fn backend(&self, direct3d: bool) -> Backend {
        match self {
            RenderMode::Hardware => Backend::OpenGl { software: false },
            RenderMode::Software(_) if !direct3d => Backend::OpenGl { software: true },
            RenderMode::Software(SoftwareReason::Fallback(_)) => {
                Backend::Direct3d { warp_only: false }
            }
            RenderMode::Software(_) => Backend::Direct3d { warp_only: true },
        }
    }

    /// Applies the mode to the native options and, for software OpenGL, to
    /// this process's environment before any OpenGL library is loaded.
    pub(super) fn apply(&self, options: &mut eframe::NativeOptions) {
        match self.backend(DIRECT3D) {
            Backend::OpenGl { software } => {
                // Explicit: eframe prefers wgpu when both renderers are built (Windows).
                options.renderer = eframe::Renderer::Glow;
                if !software {
                    return;
                }
                // A config without hardware acceleration (EGL/CGL honour it).
                options.glow_options.hardware_acceleration =
                    eframe::egui_glow::HardwareAcceleration::Off;
                // Mesa: llvmpipe instead of the GPU driver, for GLX and EGL alike.
                #[cfg(all(unix, not(target_os = "macos")))]
                if std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_none() {
                    std::env::set_var("LIBGL_ALWAYS_SOFTWARE", "1");
                }
            }
            #[cfg(windows)]
            Backend::Direct3d { warp_only } => direct3d::configure(options, warp_only),
            #[cfg(not(windows))]
            Backend::Direct3d { .. } => {
                unreachable!("Direct3D is selected only in Windows builds")
            }
        }
    }
}

/// A graphics adapter's kind, as Direct3D 12 reports it.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AdapterKind {
    Discrete,
    Integrated,
    Virtual,
    Other,
    /// WARP (the Microsoft Basic Render Driver).
    Cpu,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl AdapterKind {
    fn rank(self) -> u8 {
        match self {
            AdapterKind::Discrete => 0,
            AdapterKind::Integrated => 1,
            AdapterKind::Virtual => 2,
            AdapterKind::Other => 3,
            AdapterKind::Cpu => 4,
        }
    }
}

/// The adapter to draw with among `adapters` (kind, can present to the
/// window): a GPU before a virtual or unknown adapter, WARP last; with
/// `warp_only` only WARP. `None` when no adapter qualifies.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn pick_adapter(adapters: &[(AdapterKind, bool)], warp_only: bool) -> Option<usize> {
    adapters
        .iter()
        .enumerate()
        .filter(|(_, (kind, presents))| *presents && (!warp_only || *kind == AdapterKind::Cpu))
        .min_by_key(|(index, (kind, _))| (kind.rank(), *index))
        .map(|(index, _)| index)
}

#[cfg(windows)]
mod direct3d {
    use super::{pick_adapter, AdapterKind};
    use eframe::egui_wgpu::{WgpuSetup, WgpuSetupCreateNew};

    /// wgpu with the Direct3D 12 backend only and RustPy's adapter choice.
    pub(super) fn configure(options: &mut eframe::NativeOptions, warp_only: bool) {
        options.renderer = eframe::Renderer::Wgpu;
        let mut setup = WgpuSetupCreateNew::without_display_handle();
        setup.instance_descriptor.backends = wgpu::Backends::DX12;
        setup.native_adapter_selector = Some(std::sync::Arc::new(move |adapters, surface| {
            select(adapters, surface, warp_only)
        }));
        options.wgpu_options.wgpu_setup = WgpuSetup::CreateNew(setup);
    }

    pub(super) fn kind(device_type: wgpu::DeviceType) -> AdapterKind {
        match device_type {
            wgpu::DeviceType::DiscreteGpu => AdapterKind::Discrete,
            wgpu::DeviceType::IntegratedGpu => AdapterKind::Integrated,
            wgpu::DeviceType::VirtualGpu => AdapterKind::Virtual,
            wgpu::DeviceType::Other => AdapterKind::Other,
            wgpu::DeviceType::Cpu => AdapterKind::Cpu,
        }
    }

    fn select(
        adapters: &[wgpu::Adapter],
        surface: Option<&wgpu::Surface<'_>>,
        warp_only: bool,
    ) -> Result<wgpu::Adapter, String> {
        let candidates: Vec<(AdapterKind, bool)> = adapters
            .iter()
            .map(|adapter| {
                (
                    kind(adapter.get_info().device_type),
                    surface.is_none_or(|surface| adapter.is_surface_supported(surface)),
                )
            })
            .collect();
        if let Some(index) = pick_adapter(&candidates, warp_only) {
            return Ok(adapters[index].clone());
        }
        let found: Vec<String> = adapters
            .iter()
            .zip(&candidates)
            .map(|(adapter, (kind, presents))| {
                let name = adapter.get_info().name;
                if *presents {
                    format!("{name} ({kind:?})")
                } else {
                    format!("{name} ({kind:?}, cannot draw to the window)")
                }
            })
            .collect();
        let wanted = if warp_only {
            "no WARP adapter"
        } else {
            "no Direct3D 12 adapter"
        };
        Err(if found.is_empty() {
            format!("{wanted}: Direct3D 12 lists no adapter")
        } else {
            format!(
                "{wanted} can draw to the window (found: {})",
                found.join(", ")
            )
        })
    }
}

/// What the system's OpenGL offers to a plain window: `Ok(version, renderer)`
/// from a context made with the classic pixel-format path, or why none could
/// be made.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) type OpenGlProbe = Result<(String, String), String>;

/// The major version at the start of an OpenGL version string ("4.6.0 NVIDIA
/// 560.94", "1.1.0").
#[cfg_attr(not(windows), allow(dead_code))]
fn opengl_major(version: &str) -> Option<u32> {
    let digits: String = version
        .trim()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// Why OpenGL cannot draw RustPy, from the start-up probe, or `None` when it
/// offers 2.0 or later (or a version this check cannot read, which glow
/// itself then judges). RustPy then starts with the fallback renderer at once,
/// without first failing in egui_glow.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn opengl2_missing(probe: &OpenGlProbe) -> Option<String> {
    match probe {
        Ok((version, renderer)) => match opengl_major(version) {
            Some(major) if major < 2 => Some(format!(
                "OpenGL 2.0 is not available: the graphics driver offers OpenGL {} ({})",
                version.trim(),
                renderer.trim()
            )),
            _ => None,
        },
        Err(error) => Some(format!("OpenGL 2.0 is not available: {error}")),
    }
}

/// The render mode after the start-up OpenGL probe: a hardware start on a
/// system whose OpenGL is older than 2.0 goes straight to the fallback
/// renderer. Only builds with the Direct3D 12 renderer probe (`probe` is not
/// called otherwise, nor when another mode was already chosen).
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn after_probe(
    mode: RenderMode,
    direct3d: bool,
    probe: impl FnOnce() -> OpenGlProbe,
) -> RenderMode {
    if !direct3d || mode != RenderMode::Hardware {
        return mode;
    }
    let result = probe();
    match opengl2_missing(&result) {
        Some(reason) => {
            log::warn!("{reason}; drawing with {}", fallback_name(direct3d));
            RenderMode::Software(SoftwareReason::Fallback(reason))
        }
        None => {
            if let Ok((version, renderer)) = &result {
                log::debug!("OpenGL probe: {version} ({renderer})");
            }
            mode
        }
    }
}

/// Windows: makes an OpenGL context for a hidden window the way a classic
/// WGL program does and reads its version. With only the GDI generic driver
/// this is "1.1.0"; it takes a few milliseconds and leaves nothing behind.
/// Probing first keeps a process from holding a failed OpenGL window (and an
/// idle event loop) while a restarted one draws.
#[cfg(windows)]
pub(super) fn probe_opengl() -> OpenGlProbe {
    use windows_sys::Win32::Graphics::Gdi::{GetDC, ReleaseDC};
    use windows_sys::Win32::Graphics::OpenGL::{
        glGetString, wglCreateContext, wglDeleteContext, wglMakeCurrent, ChoosePixelFormat,
        SetPixelFormat, GL_RENDERER, GL_VERSION, PFD_DOUBLEBUFFER, PFD_DRAW_TO_WINDOW,
        PFD_MAIN_PLANE, PFD_SUPPORT_OPENGL, PFD_TYPE_RGBA, PIXELFORMATDESCRIPTOR,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP};

    fn text(pointer: *const u8) -> String {
        if pointer.is_null() {
            return String::new();
        }
        // SAFETY: glGetString returns a NUL-terminated static string.
        unsafe { std::ffi::CStr::from_ptr(pointer.cast()) }
            .to_string_lossy()
            .into_owned()
    }

    let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
    // SAFETY: plain Win32/WGL calls on handles created here; each one is
    // checked and released in reverse order before returning.
    unsafe {
        let window = CreateWindowExW(
            0,
            class.as_ptr(),
            std::ptr::null(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        );
        if window.is_null() {
            return Err(format!(
                "no window for the OpenGL check ({})",
                std::io::Error::last_os_error()
            ));
        }
        let dc = GetDC(window);
        let result = (|| {
            if dc.is_null() {
                return Err("no device context for the OpenGL check".to_string());
            }
            let descriptor = PIXELFORMATDESCRIPTOR {
                nSize: std::mem::size_of::<PIXELFORMATDESCRIPTOR>() as u16,
                nVersion: 1,
                dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
                iPixelType: PFD_TYPE_RGBA,
                cColorBits: 32,
                cDepthBits: 24,
                cStencilBits: 8,
                iLayerType: PFD_MAIN_PLANE as u8,
                ..Default::default()
            };
            let format = ChoosePixelFormat(dc, &descriptor);
            if format == 0 || SetPixelFormat(dc, format, &descriptor) == 0 {
                return Err(format!(
                    "no OpenGL pixel format ({})",
                    std::io::Error::last_os_error()
                ));
            }
            let context = wglCreateContext(dc);
            if context.is_null() {
                return Err(format!(
                    "no OpenGL context ({})",
                    std::io::Error::last_os_error()
                ));
            }
            let read = if wglMakeCurrent(dc, context) != 0 {
                let read = (
                    text(glGetString(GL_VERSION)),
                    text(glGetString(GL_RENDERER)),
                );
                wglMakeCurrent(std::ptr::null_mut(), std::ptr::null_mut());
                Ok(read)
            } else {
                Err(format!(
                    "the OpenGL context cannot be made current ({})",
                    std::io::Error::last_os_error()
                ))
            };
            wglDeleteContext(context);
            read
        })();
        if !dc.is_null() {
            ReleaseDC(window, dc);
        }
        DestroyWindow(window);
        result
    }
}

/// Logs what draws the window (one `renderer:` line; the acceptance runs read it).
pub(super) fn log_renderer(cc: &eframe::CreationContext<'_>) {
    if let Some(gl) = &cc.gl {
        use eframe::glow::HasContext;
        // SAFETY: the AppCreator runs on the native thread with its GL context
        // current, before rendering is handed to the application.
        let (version, renderer, vendor) = unsafe {
            (
                gl.get_parameter_string(eframe::glow::VERSION),
                gl.get_parameter_string(eframe::glow::RENDERER),
                gl.get_parameter_string(eframe::glow::VENDOR),
            )
        };
        log::info!("renderer: OpenGL {version}, {renderer} ({vendor})");
        return;
    }
    #[cfg(windows)]
    if let Some(state) = &cc.wgpu_render_state {
        let info = state.adapter.get_info();
        let kind = match direct3d::kind(info.device_type) {
            AdapterKind::Cpu => "CPU, software",
            AdapterKind::Discrete => "discrete GPU",
            AdapterKind::Integrated => "integrated GPU",
            AdapterKind::Virtual => "virtual GPU",
            AdapterKind::Other => "other adapter",
        };
        log::info!(
            "renderer: Direct3D 12 (wgpu {:?} backend), {} ({kind}), driver {} {}",
            info.backend,
            info.name,
            info.driver,
            info.driver_info
        );
        return;
    }
    log::info!("renderer: unknown");
}

/// How starting the native window failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum StartFailure {
    /// The OpenGL display, config, context or painter, or the Direct3D 12
    /// adapter, device or surface: another renderer may work.
    Gpu(String),
    /// Anything else (no display server, the IDE's own startup).
    Other(String),
}

impl StartFailure {
    pub(super) fn classify(error: &eframe::Error) -> StartFailure {
        let text = error.to_string();
        match error {
            eframe::Error::Glutin(_)
            | eframe::Error::NoGlutinConfigs(..)
            | eframe::Error::OpenGL(_) => StartFailure::Gpu(text),
            #[cfg(windows)]
            eframe::Error::Wgpu(_) => StartFailure::Gpu(text),
            _ => StartFailure::Other(text),
        }
    }

    fn text(&self) -> &str {
        match self {
            StartFailure::Gpu(text) | StartFailure::Other(text) => text,
        }
    }
}

/// Whether to start again with the fallback renderer after `failure`: only for
/// a GPU failure before the IDE window was created (`app_started` false; a
/// retry would otherwise open the project twice), and only once (`mode` is
/// software in the restarted process and when software rendering was forced).
pub(super) fn should_retry(failure: &StartFailure, app_started: bool, mode: &RenderMode) -> bool {
    matches!(failure, StartFailure::Gpu(_)) && !app_started && *mode == RenderMode::Hardware
}

/// The name of the renderer the retry uses.
fn fallback_name(direct3d: bool) -> &'static str {
    if direct3d {
        "Direct3D 12"
    } else {
        "software rendering"
    }
}

/// Why no window could be drawn after `error` (the last renderer's failure) in
/// `mode`, and what to do about it.
pub(super) fn start_failure_message(error: &str, mode: &RenderMode, direct3d: bool) -> String {
    let what = match (mode, direct3d) {
        (RenderMode::Software(SoftwareReason::Fallback(opengl)), true) => format!(
            "the graphics driver offers no OpenGL 2.0 and Direct3D 12 failed as well.\n\n\
             OpenGL: {opengl}\nDirect3D 12: {error}"
        ),
        (RenderMode::Software(SoftwareReason::Fallback(opengl)), false) => format!(
            "the graphics driver could not create an OpenGL 2.0 context, and software OpenGL \
             failed as well.\n\nGPU: {opengl}\nSoftware OpenGL: {error}"
        ),
        (RenderMode::Software(reason), true) => format!(
            "software rendering with WARP, Windows' Direct3D 12 software renderer, failed \
             ({error}). It is on because {}; start RustPy without --software-rendering, or set \
             \"software_rendering\" to false in the \"platform\" section of RustPy's \
             settings.json.",
            match reason {
                SoftwareReason::Flag => "of --software-rendering",
                _ => "Settings › Appearance › Use software rendering is on",
            }
        ),
        (RenderMode::Software(_), false) => {
            format!("software OpenGL could not create a context ({error}).")
        }
        (RenderMode::Hardware, _) => {
            format!("the graphics driver could not create an OpenGL 2.0 context ({error}).")
        }
    };
    let advice = if direct3d {
        "RustPy needs a graphics driver with OpenGL 2.0 or Direct3D 12. Install or update the \
         driver for the graphics adapter, from its manufacturer or through Windows Update. In a \
         virtual machine, install the guest additions' display driver or turn on 3D \
         acceleration."
    } else {
        "RustPy needs OpenGL 2.0 or later. Install or update the graphics driver, or Mesa's \
         software OpenGL (llvmpipe)."
    };
    format!("RustPy cannot draw its window: {what}\n\n{advice}")
}

/// Runs the window (`run` reports its failure) and retries once with the
/// fallback renderer through `restart`, which receives the reason and returns
/// the exit code of the restarted process. A GPU failure that no renderer is
/// left for goes to `report` (the start-up failure message) before it is
/// returned as the error.
pub(super) fn run_with_fallback(
    mode: &RenderMode,
    direct3d: bool,
    app_started: impl Fn() -> bool,
    run: impl FnOnce() -> Result<(), StartFailure>,
    restart: impl FnOnce(&str) -> std::io::Result<i32>,
    report: impl FnOnce(&str),
) -> anyhow::Result<i32> {
    let failure = match run() {
        Ok(()) => return Ok(0),
        Err(failure) => failure,
    };
    let started = app_started();
    if !should_retry(&failure, started, mode) {
        if matches!(failure, StartFailure::Gpu(_)) && !started {
            let message = start_failure_message(failure.text(), mode, direct3d);
            report(&message);
            return Err(anyhow::anyhow!(message));
        }
        return Err(anyhow::anyhow!("{}", failure.text()));
    }
    let fallback = fallback_name(direct3d);
    log::warn!(
        "the GPU OpenGL context failed ({}); restarting with {fallback}",
        failure.text()
    );
    eprintln!(
        "rustpy: the GPU OpenGL context failed ({}); retrying with {fallback}",
        failure.text()
    );
    restart(failure.text()).map_err(|e| {
        let message = start_failure_message(
            &format!(
                "{} (restarting with {fallback} failed: {e})",
                failure.text()
            ),
            mode,
            direct3d,
        );
        report(&message);
        anyhow::anyhow!(message)
    })
}

/// Starts this program again with the same arguments and the fallback
/// renderer, and waits for it (its exit status becomes this process's).
pub(super) fn restart_with_fallback_renderer(reason: &str) -> std::io::Result<i32> {
    let exe = std::env::current_exe()?;
    let mut command = std::process::Command::new(exe);
    command
        .args(std::env::args_os().skip(1))
        .env(RETRY_GUARD_ENV, retry_reason(reason));
    #[cfg(all(unix, not(target_os = "macos")))]
    command.env("LIBGL_ALWAYS_SOFTWARE", "1");
    let status = command.status()?;
    Ok(status.code().unwrap_or(1))
}

/// Shows the start-up failure message where the user sees it: a message box
/// on Windows (a windowed program has no console there), unless
/// [`NO_ERROR_DIALOG_ENV`] is set. The caller logs it and prints it to stderr.
pub(super) fn show_start_failure(message: &str) {
    #[cfg(windows)]
    if std::env::var_os(NO_ERROR_DIALOG_ENV).is_none() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            MessageBoxW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND,
        };
        let wide = |text: &str| -> Vec<u16> {
            text.encode_utf16()
                .map(|unit| if unit == 0 { u16::from(b' ') } else { unit })
                .chain(std::iter::once(0))
                .collect()
        };
        let text = wide(message);
        let caption = wide("RustPy cannot start");
        // SAFETY: both strings are NUL-terminated UTF-16 that outlive the call;
        // a null owner window is allowed.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                caption.as_ptr(),
                MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
            );
        }
    }
    #[cfg(not(windows))]
    let _ = message;
}

/// The reason passed to the restarted process: one line, bounded, never empty.
fn retry_reason(reason: &str) -> String {
    let line: String = reason
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(300)
        .collect();
    if line.is_empty() {
        "unknown error".into()
    } else {
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn no_env(_: &str) -> Option<OsString> {
        None
    }

    fn no_report(message: &str) {
        panic!("unexpected start-up failure report: {message}");
    }

    const NO_OPENGL2: &str = "egui_glow requires opengl 2.0+. ";

    #[test]
    fn flag_setting_and_retry_guard_select_software_rendering() {
        assert_eq!(
            RenderMode::select(false, false, no_env),
            RenderMode::Hardware
        );
        assert_eq!(
            RenderMode::select(true, true, no_env),
            RenderMode::Software(SoftwareReason::Flag)
        );
        assert_eq!(
            RenderMode::select(false, true, no_env),
            RenderMode::Software(SoftwareReason::Setting)
        );
        let guard = |name: &str| (name == RETRY_GUARD_ENV).then(|| OsString::from("no EGL config"));
        assert_eq!(
            RenderMode::select(false, false, guard),
            RenderMode::Software(SoftwareReason::Fallback("no EGL config".into()))
        );
        let empty = |name: &str| (name == RETRY_GUARD_ENV).then(OsString::new);
        assert_eq!(
            RenderMode::select(false, false, empty),
            RenderMode::Software(SoftwareReason::Fallback("unknown error".into()))
        );
    }

    #[test]
    fn windows_falls_back_to_direct3d_and_other_systems_to_software_opengl() {
        let fallback = RenderMode::Software(SoftwareReason::Fallback(NO_OPENGL2.into()));
        let forced = [
            RenderMode::Software(SoftwareReason::Flag),
            RenderMode::Software(SoftwareReason::Setting),
        ];
        for direct3d in [false, true] {
            assert_eq!(
                RenderMode::Hardware.backend(direct3d),
                Backend::OpenGl { software: false },
                "OpenGL on the GPU comes first everywhere"
            );
        }
        // Without OpenGL 2, Windows draws with any Direct3D 12 adapter: setting
        // LIBGL_ALWAYS_SOFTWARE (the earlier retry) does nothing there.
        assert_eq!(
            fallback.backend(true),
            Backend::Direct3d { warp_only: false }
        );
        assert_eq!(fallback.backend(false), Backend::OpenGl { software: true });
        for mode in forced {
            assert_eq!(mode.backend(true), Backend::Direct3d { warp_only: true });
            assert_eq!(mode.backend(false), Backend::OpenGl { software: true });
        }
    }

    #[test]
    fn the_gpu_is_preferred_and_warp_is_the_last_adapter() {
        use AdapterKind::*;
        assert_eq!(pick_adapter(&[], false), None);
        // The hosted Windows runner: only the Microsoft Basic Render Driver.
        assert_eq!(pick_adapter(&[(Cpu, true)], false), Some(0));
        assert_eq!(
            pick_adapter(&[(Cpu, true), (Integrated, true), (Discrete, true)], false),
            Some(2)
        );
        assert_eq!(
            pick_adapter(&[(Cpu, true), (Virtual, true), (Other, true)], false),
            Some(1)
        );
        assert_eq!(
            pick_adapter(&[(Discrete, false), (Cpu, true)], false),
            Some(1),
            "an adapter that cannot present to the window is skipped"
        );
        assert_eq!(
            pick_adapter(&[(Integrated, true), (Integrated, true)], false),
            Some(0)
        );
        // Software rendering: WARP only.
        assert_eq!(
            pick_adapter(&[(Discrete, true), (Cpu, true)], true),
            Some(1)
        );
        assert_eq!(pick_adapter(&[(Discrete, true)], true), None);
        assert_eq!(pick_adapter(&[(Cpu, false)], true), None);
    }

    #[test]
    fn only_an_early_gpu_failure_in_hardware_mode_retries() {
        let gpu = StartFailure::Gpu("context creation failed".into());
        let other = StartFailure::Other("no display".into());
        let hardware = RenderMode::Hardware;
        assert!(should_retry(&gpu, false, &hardware));
        assert!(
            !should_retry(&gpu, true, &hardware),
            "the IDE already started"
        );
        assert!(!should_retry(&other, false, &hardware));
        for reason in [
            SoftwareReason::Flag,
            SoftwareReason::Setting,
            SoftwareReason::Fallback("x".into()),
        ] {
            assert!(
                !should_retry(&gpu, false, &RenderMode::Software(reason)),
                "software rendering never retries (no restart loop)"
            );
        }
    }

    #[test]
    fn injected_gpu_failure_restarts_once_with_the_reason() {
        for direct3d in [false, true] {
            let restarts = Cell::new(0);
            let code = run_with_fallback(
                &RenderMode::Hardware,
                direct3d,
                || false,
                || Err(StartFailure::Gpu("GL 3.0 unsupported".into())),
                |reason| {
                    restarts.set(restarts.get() + 1);
                    assert_eq!(reason, "GL 3.0 unsupported");
                    Ok(7)
                },
                no_report,
            )
            .unwrap();
            assert_eq!(
                (code, restarts.get()),
                (7, 1),
                "the restarted process reports its own failure"
            );
        }

        // Success and other failures never restart.
        let ok = run_with_fallback(
            &RenderMode::Hardware,
            true,
            || false,
            || Ok(()),
            |_| panic!("no restart"),
            no_report,
        );
        assert_eq!(ok.unwrap(), 0);
        let err = run_with_fallback(
            &RenderMode::Hardware,
            true,
            || false,
            || Err(StartFailure::Other("no display".into())),
            |_| panic!("no restart"),
            no_report,
        );
        assert_eq!(err.unwrap_err().to_string(), "no display");
        let err = run_with_fallback(
            &RenderMode::Hardware,
            true,
            || true,
            || Err(StartFailure::Gpu("lost context".into())),
            |_| panic!("no restart after the IDE started"),
            no_report,
        );
        assert_eq!(err.unwrap_err().to_string(), "lost context");
    }

    /// The restarted process on Windows: OpenGL 2 was missing and Direct3D 12
    /// failed too. The message names both errors and what to install.
    #[test]
    fn when_direct3d_fails_too_the_message_explains_the_missing_driver() {
        let mode = RenderMode::select(false, false, |name| {
            (name == RETRY_GUARD_ENV).then(|| NO_OPENGL2.into())
        });
        let reported = RefCell::new(Vec::<String>::new());
        let err = run_with_fallback(
            &mode,
            true,
            || false,
            || {
                Err(StartFailure::Gpu(
                    "Adapter selection failed: no Direct3D 12 adapter".into(),
                ))
            },
            |_| panic!("no second restart"),
            |message| reported.borrow_mut().push(message.to_string()),
        )
        .unwrap_err()
        .to_string();
        let reported = reported.into_inner();
        assert_eq!(reported.len(), 1, "one message box");
        assert_eq!(reported[0], err, "the box shows the logged error");
        for part in [
            "RustPy cannot draw its window",
            "requires opengl 2.0",
            "no Direct3D 12 adapter",
            "OpenGL 2.0 or Direct3D 12",
            "Windows Update",
        ] {
            assert!(err.contains(part), "{part:?} missing from {err}");
        }

        // Linux and macOS: software OpenGL was the fallback.
        let err = run_with_fallback(
            &RenderMode::Software(SoftwareReason::Fallback("no GLX visual".into())),
            false,
            || false,
            || Err(StartFailure::Gpu("llvmpipe missing".into())),
            |_| panic!("no second restart"),
            |_| {},
        )
        .unwrap_err()
        .to_string();
        for part in ["no GLX visual", "llvmpipe missing", "Mesa"] {
            assert!(err.contains(part), "{part:?} missing from {err}");
        }
        assert!(!err.contains("Direct3D"), "{err}");
    }

    #[test]
    fn forced_software_rendering_failure_says_how_to_turn_it_off() {
        let flag = start_failure_message(
            "no WARP adapter",
            &RenderMode::Software(SoftwareReason::Flag),
            true,
        );
        assert!(flag.contains("without --software-rendering"), "{flag}");
        let setting = start_failure_message(
            "no WARP adapter",
            &RenderMode::Software(SoftwareReason::Setting),
            true,
        );
        assert!(
            setting.contains("\"software_rendering\" to false"),
            "{setting}"
        );
        assert!(setting.contains("no WARP adapter"), "{setting}");
    }

    #[test]
    fn a_failed_restart_keeps_the_original_error_and_is_reported() {
        let reported = Cell::new(0);
        let err = run_with_fallback(
            &RenderMode::Hardware,
            true,
            || false,
            || Err(StartFailure::Gpu("bad driver".into())),
            |_| Err(std::io::Error::other("exec failed")),
            |_| reported.set(reported.get() + 1),
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("bad driver") && err.contains("exec failed"),
            "{err}"
        );
        assert!(err.contains("restarting with Direct3D 12 failed"), "{err}");
        assert_eq!(reported.get(), 1);
    }

    #[test]
    fn app_creation_errors_are_not_gpu_failures() {
        let error = eframe::Error::AppCreation("startup failed".into());
        assert!(matches!(
            StartFailure::classify(&error),
            StartFailure::Other(_)
        ));
    }

    #[test]
    fn restart_reason_is_one_bounded_line() {
        assert_eq!(retry_reason("a\n  b\tc"), "a b c");
        assert_eq!(retry_reason("   "), "unknown error");
        assert_eq!(retry_reason(&"x".repeat(1000)).len(), 300);
    }

    #[test]
    fn opengl_older_than_2_selects_direct3d_without_a_failed_start() {
        // The hosted Windows runner, a VM or RDP session with the GDI generic driver.
        let generic = || Ok(("1.1.0".to_string(), "GDI Generic".to_string()));
        let mode = after_probe(RenderMode::Hardware, true, generic);
        let RenderMode::Software(SoftwareReason::Fallback(reason)) = &mode else {
            panic!("{mode:?}");
        };
        assert!(reason.contains("OpenGL 1.1.0 (GDI Generic)"), "{reason}");
        assert_eq!(mode.backend(true), Backend::Direct3d { warp_only: false });

        // A real driver keeps OpenGL.
        for version in [
            "2.1 Mesa",
            "4.6.0 NVIDIA 560.94",
            "3.3.0 - Build 31.0.101",
            "garbled",
        ] {
            let probe = || Ok((version.to_string(), "GPU".to_string()));
            assert_eq!(
                after_probe(RenderMode::Hardware, true, probe),
                RenderMode::Hardware,
                "{version}"
            );
        }
        // No context at all: Direct3D 12 is tried directly.
        let none = || Err("no OpenGL pixel format".to_string());
        assert!(matches!(
            after_probe(RenderMode::Hardware, true, none),
            RenderMode::Software(SoftwareReason::Fallback(reason)) if reason.contains("no OpenGL pixel format")
        ));
        // No probe without the Direct3D renderer, after a retry or when software was asked for.
        let never = || -> OpenGlProbe { panic!("no probe") };
        assert_eq!(
            after_probe(RenderMode::Hardware, false, never),
            RenderMode::Hardware
        );
        let forced = RenderMode::Software(SoftwareReason::Setting);
        assert_eq!(after_probe(forced.clone(), true, never), forced);
        assert_eq!(opengl_major(" 1.1.0"), Some(1));
        assert_eq!(opengl_major("OpenGL ES 3.2"), None);
    }

    /// Direct3D 12 failing after the probe chose it: no restart, the
    /// start-up failure message names both.
    #[test]
    fn direct3d_failing_after_the_probe_is_reported_without_a_restart() {
        let mode = after_probe(RenderMode::Hardware, true, || {
            Ok(("1.1.0".into(), "GDI Generic".into()))
        });
        let reported = Cell::new(0);
        let err = run_with_fallback(
            &mode,
            true,
            || false,
            || Err(StartFailure::Gpu("no Direct3D 12 adapter".into())),
            |_| panic!("no restart"),
            |_| reported.set(reported.get() + 1),
        )
        .unwrap_err()
        .to_string();
        assert_eq!(reported.get(), 1);
        assert!(
            err.contains("OpenGL 1.1.0") && err.contains("no Direct3D 12 adapter"),
            "{err}"
        );
    }

    #[test]
    fn notification_names_the_reason_and_the_renderer() {
        assert!(SoftwareReason::Flag
            .message_for(false)
            .contains("--software-rendering"));
        assert!(SoftwareReason::Setting
            .message_for(false)
            .contains("Use software rendering"));
        assert!(SoftwareReason::Fallback("no GLX visual".into())
            .message_for(false)
            .contains("no GLX visual"));
        let windows = SoftwareReason::Fallback(NO_OPENGL2.into());
        assert!(windows.message_for(true).contains("Direct3D 12"));
        assert!(windows.message_for(true).contains("requires opengl 2.0"));
        assert_eq!(windows.title_for(true), "Direct3D rendering is active");
        assert_eq!(windows.title_for(false), "Software rendering is active");
        assert!(SoftwareReason::Flag.message_for(true).contains("WARP"));
        assert_eq!(
            SoftwareReason::Setting.title_for(true),
            "Software rendering is active"
        );
    }
}
