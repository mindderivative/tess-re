//! The user-facing text for "no GPU adapter", and the one-time warning
//! for a software (CPU) Vulkan adapter.
//!
//! `no_adapter_message` and `should_warn` are pure so tests can cover
//! them; `gather_hint_env` does the filesystem and environment reads.

use std::path::Path;
use std::sync::Once;

/// Directories where a Vulkan loader looks for ICD (driver) manifests.
const ICD_DIRS: [&str; 2] = ["/usr/share/vulkan/icd.d", "/etc/vulkan/icd.d"];

/// Package names per distribution family: (family, packages).
const PACKAGES: [(&str, &str); 3] = [
    (
        "Debian/Ubuntu",
        "mesa-vulkan-drivers libvulkan1 vulkan-tools",
    ),
    ("Fedora", "mesa-vulkan-drivers vulkan-loader vulkan-tools"),
    (
        "Arch",
        "vulkan-icd-loader vulkan-tools, plus vulkan-radeon, vulkan-intel, nvidia-utils or vulkan-swrast",
    ),
];

/// Facts about the machine, gathered by the caller.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct HintEnv {
    /// `DISPLAY` or `WAYLAND_DISPLAY` is set.
    pub display_set: bool,
    /// Any `*.json` ICD manifest exists in the standard directories.
    pub icd_files_found: bool,
    /// `VK_ICD_FILENAMES` or `VK_DRIVER_FILES` is set (the variable name).
    pub icd_override: Option<String>,
    /// That override names a file that does not exist.
    pub icd_override_missing: bool,
}

pub(crate) fn gather_hint_env() -> HintEnv {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let display_set = var("DISPLAY").is_some() || var("WAYLAND_DISPLAY").is_some();
    let icd_files_found = ICD_DIRS.iter().any(|dir| {
        std::fs::read_dir(dir).is_ok_and(|entries| {
            entries
                .flatten()
                .any(|e| e.path().extension().is_some_and(|x| x == "json"))
        })
    });
    let mut icd_override = None;
    let mut icd_override_missing = false;
    for name in ["VK_ICD_FILENAMES", "VK_DRIVER_FILES"] {
        if let Some(value) = var(name) {
            icd_override_missing = value.split(':').any(|p| !Path::new(p).exists());
            icd_override = Some(name.to_string());
            break;
        }
    }
    HintEnv {
        display_set,
        icd_files_found,
        icd_override,
        icd_override_missing,
    }
}

/// `prefix: err`, then what tre needs and how to fix it.
pub(crate) fn no_adapter_message(prefix: &str, err: &str, env: &HintEnv) -> String {
    let mut out = format!("{prefix}: {err}\n");
    out.push_str("tess_re needs a Vulkan driver: your GPU's driver, or Mesa's software driver (lavapipe) on a machine without a GPU.\n");
    let diagnosis = if let (Some(name), true) = (&env.icd_override, env.icd_override_missing) {
        format!("{name} points to a file that does not exist.")
    } else if !env.icd_files_found && env.icd_override.is_none() {
        "No Vulkan driver (ICD) files were found.".to_string()
    } else {
        "Driver files were found, but no adapter could use the surface: see the error above."
            .to_string()
    };
    out.push_str(&diagnosis);
    out.push('\n');
    if !env.display_set {
        out.push_str("Neither DISPLAY nor WAYLAND_DISPLAY is set.\n");
    }
    out.push_str("Check with: vulkaninfo --summary\nInstall packages:\n");
    for (family, packages) in PACKAGES {
        out.push_str(&format!("  {family}: {packages}\n"));
    }
    out.push_str("To pick a driver: VK_ICD_FILENAMES or VK_DRIVER_FILES (path to an ICD .json), WGPU_BACKEND=vulkan.");
    out
}

/// The message for a failed adapter request, reading the machine's state.
pub(crate) fn no_adapter_error(prefix: &str, err: &str) -> String {
    no_adapter_message(prefix, err, &gather_hint_env())
}

/// Warn about a CPU adapter, unless quiet or it is not a CPU adapter.
pub(crate) fn should_warn(device_type: wgpu::DeviceType, quiet: bool) -> bool {
    device_type == wgpu::DeviceType::Cpu && !quiet
}

/// Print the software-adapter warning at most once per process.
pub(crate) fn warn_if_software(info: &wgpu::AdapterInfo) {
    static ONCE: Once = Once::new();
    let quiet = std::env::var("TESS_RE_QUIET_SOFTWARE_ADAPTER").is_ok_and(|v| v == "1");
    if should_warn(info.device_type, quiet) {
        ONCE.call_once(|| {
            eprintln!(
                "tess_re: using a software Vulkan adapter ({}): rendering is on the CPU and slow; install a GPU driver if this machine has a GPU",
                info.name
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(icd: bool, over: Option<&str>, missing: bool, display: bool) -> HintEnv {
        HintEnv {
            display_set: display,
            icd_files_found: icd,
            icd_override: over.map(String::from),
            icd_override_missing: missing,
        }
    }

    #[test]
    fn keeps_prefix_and_error() {
        let m = no_adapter_message(
            "no GPU adapter available to render a snapshot",
            "boom",
            &env(true, None, false, true),
        );
        assert!(m.starts_with("no GPU adapter available to render a snapshot: boom\n"));
    }

    #[test]
    fn variants() {
        let none = no_adapter_message("p", "e", &env(false, None, false, true));
        assert!(none.contains("No Vulkan driver (ICD) files were found."));
        let found = no_adapter_message("p", "e", &env(true, None, false, true));
        assert!(found.contains("no adapter could use the surface: see the error above"));
        let missing =
            no_adapter_message("p", "e", &env(true, Some("VK_ICD_FILENAMES"), true, true));
        assert!(missing.contains("VK_ICD_FILENAMES points to a file that does not exist"));
        let nodisp = no_adapter_message("p", "e", &env(true, None, false, false));
        assert!(nodisp.contains("Neither DISPLAY nor WAYLAND_DISPLAY"));
        assert!(!found.contains("Neither DISPLAY"));
    }

    #[test]
    fn table_and_hints_present_and_linux_only() {
        let m = no_adapter_message("p", "e", &env(false, None, false, true));
        for (family, packages) in PACKAGES {
            assert!(m.contains(family) && m.contains(packages));
        }
        assert!(m.contains("vulkaninfo --summary"));
        assert!(m.contains("WGPU_BACKEND"));
        assert!(m.contains("lavapipe"));
        let lower = m.to_lowercase();
        assert!(!lower.contains("macos") && !lower.contains("windows"));
        assert!(m.lines().count() <= 12, "{m}");
    }

    #[test]
    fn deterministic() {
        let e = env(false, None, false, true);
        assert_eq!(
            no_adapter_message("p", "e", &e),
            no_adapter_message("p", "e", &e)
        );
    }

    #[test]
    fn warns_only_for_cpu_when_not_quiet() {
        use wgpu::DeviceType as D;
        assert!(should_warn(D::Cpu, false));
        assert!(!should_warn(D::Cpu, true));
        for t in [D::Other, D::VirtualGpu, D::IntegratedGpu, D::DiscreteGpu] {
            assert!(!should_warn(t, false));
        }
    }
}
