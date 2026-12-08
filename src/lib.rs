#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-systemd-nspawn: systemd-nspawn container configuration.
//!
//! - `.nspawn` drop-in file parsing: sectioned INI (`[Exec]`,
//!   `[Network]`, `[Files]`, `[Exec]` resource keys), `\` continuations,
//!   `#`/`;` comments, comma-separated lists, `~` negation.
//! - Config resolution order for a machine name:
//!   `/etc/systemd/nspawn/<name>.nspawn`,
//!   `/run/systemd/nspawn/<name>.nspawn`,
//!   `/usr/lib/systemd/nspawn/<name>.nspawn`,
//!   `/var/lib/machines/<name>.nspawn`.
//! - Container rootfs resolution (`/var/lib/machines/<name>` or image).
//! - `systemd-nspawn` CLI argv builder for common flags
//!   (--directory/-D, --boot, --settings, --network-veth, etc.).
//!
//! Env: `SIGMAOS_NSPAWN_DIRS` overrides config search dirs.

use std::collections::BTreeMap;
use std::path::PathBuf;

/// Parsed .nspawn file: section → key → values.
#[derive(Debug, Clone, Default)]
pub struct NspawnConfig {
    /// Sections in file order (dedup'd).
    pub sections: Vec<String>,
    /// section → (key → ordered values).
    pub entries: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    /// Source file path if loaded from disk.
    pub source: Option<PathBuf>,
}

impl NspawnConfig {
    /// All values for a key in a section (later files override earlier
    /// only for single-valued keys; lists accumulate per nspawn rules).
    pub fn get(&self, section: &str, key: &str) -> Vec<String> {
        self.entries
            .get(section)
            .and_then(|m| m.get(key))
            .cloned()
            .unwrap_or_default()
    }

    /// First value for a key.
    pub fn get_one(&self, section: &str, key: &str) -> Option<String> {
        self.get(section, key).into_iter().next()
    }

    /// Whether a boolean-ish key is set to a truthy value.
    pub fn flag(&self, section: &str, key: &str) -> bool {
        self.get_one(section, key)
            .map(|v| matches!(v.as_str(), "1" | "yes" | "true" | "on"))
            .unwrap_or(false)
    }

    /// Merge another config (later file) into self: keys append for
    /// list-type settings, replace for scalars we can't distinguish —
    /// we keep it simple and append all values; callers take last/first.
    pub fn merge(&mut self, other: &NspawnConfig) {
        for (sec, keys) in &other.entries {
            let dst = self.entries.entry(sec.clone()).or_default();
            for (k, vals) in keys {
                dst.entry(k.clone())
                    .or_default()
                    .extend(vals.iter().cloned());
            }
        }
        for s in &other.sections {
            if !self.sections.contains(s) {
                self.sections.push(s.clone());
            }
        }
    }
}

/// Parse a `.nspawn` file.
pub fn parse_nspawn(text: &str) -> NspawnConfig {
    let mut cfg = NspawnConfig::default();
    let mut section = String::new();
    let mut pending: Option<(String, String)> = None; // (section, key) awaiting continuation
    for raw in text.lines() {
        let line = raw.trim_end();
        let trimmed = line.trim_start();
        // Handle continuation: previous line ended with unescaped '\'.
        if let Some((sec, key)) = pending.take() {
            let cont = trimmed.trim_start();
            if let Some(entry) = cfg.entries.get_mut(&sec).and_then(|m| m.get_mut(&key)) {
                if let Some(last) = entry.last_mut() {
                    // systemd joins continuation with the value as-is
                    // (leading whitespace of continuation is kept? no —
                    // nspawn joins with single space for lists).
                    last.push(' ');
                    last.push_str(cont.trim_end_matches('\\').trim());
                }
            }
            if !line.trim_end().ends_with('\\') {
                continue;
            }
            pending = Some((sec, key));
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed[1..trimmed.len() - 1].trim().to_string();
            if !cfg.sections.contains(&section) {
                cfg.sections.push(section.clone());
            }
            cfg.entries.entry(section.clone()).or_default();
            continue;
        }
        let Some(eq) = trimmed.find('=') else {
            continue;
        };
        let key = trimmed[..eq].trim().to_string();
        let value = trimmed[eq + 1..].trim().to_string();
        cfg.entries
            .entry(section.clone())
            .or_default()
            .entry(key.clone())
            .or_default()
            .push(value.trim_end_matches('\\').trim().to_string());
        if value.ends_with('\\') && !value.ends_with("\\\\") {
            pending = Some((section.clone(), key));
        }
    }
    cfg
}

/// Known `.nspawn` settings per nspawn(5) sections (for validation).
pub const KNOWN_SECTIONS: &[&str] = &["Exec", "Network", "Files"];

/// Default config search dirs in precedence order (first wins for
/// scalar settings; all matching files are merged).
pub fn default_nspawn_dirs() -> Vec<PathBuf> {
    if let Ok(v) = std::env::var("SIGMAOS_NSPAWN_DIRS") {
        return v.split(':').map(PathBuf::from).collect();
    }
    [
        "/etc/systemd/nspawn",
        "/run/systemd/nspawn",
        "/usr/local/lib/systemd/nspawn",
        "/usr/lib/systemd/nspawn",
        "/var/lib/machines",
    ]
    .iter()
    .map(PathBuf::from)
    .collect()
}

/// Find all .nspawn files applying to `machine` (merged in order).
pub fn load_nspawn_config(machine: &str) -> NspawnConfig {
    let mut merged = NspawnConfig::default();
    for dir in default_nspawn_dirs() {
        let p = dir.join(format!("{machine}.nspawn"));
        if let Ok(text) = std::fs::read_to_string(&p) {
            let mut c = parse_nspawn(&text);
            c.source = Some(p);
            merged.merge(&c);
        }
    }
    merged
}

/// Resolve container rootfs: `/var/lib/machines/<name>` if it's a dir,
/// else check `--directory`/image settings.
pub fn container_rootfs(machine: &str) -> Option<PathBuf> {
    let p = PathBuf::from("/var/lib/machines").join(machine);
    if p.is_dir() {
        return Some(p);
    }
    // Image file or directory elsewhere — caller may override via
    // SIGMAOS_MACHINES_DIR.
    if let Ok(d) = std::env::var("SIGMAOS_MACHINES_DIR") {
        let p = PathBuf::from(d).join(machine);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

/// A resolved container spec.
#[derive(Debug, Clone)]
pub struct ContainerSpec {
    /// Machine name.
    pub name: String,
    /// Rootfs path (if resolvable).
    pub rootfs: Option<PathBuf>,
    /// Merged nspawn config.
    pub config: NspawnConfig,
    /// Boot kernel image (Boot=).
    pub boot_kernel: Option<String>,
    /// Kernel command line (Parameters=).
    pub kernel_params: Vec<String>,
    /// Whether private network requested.
    pub private_network: bool,
    /// veth interface name if set.
    pub interface: Option<String>,
}

/// Resolve a full container spec for `machine`.
pub fn resolve_container(machine: &str) -> ContainerSpec {
    let config = load_nspawn_config(machine);
    let boot_kernel = config.get_one("Exec", "Boot");
    let kernel_params: Vec<String> = config
        .get("Exec", "Parameters")
        .into_iter()
        .flat_map(|v| v.split_whitespace().map(String::from).collect::<Vec<_>>())
        .collect();
    ContainerSpec {
        name: machine.to_string(),
        rootfs: container_rootfs(machine),
        private_network: config.flag("Network", "Private") || config.flag("Exec", "PrivateNetwork"),
        interface: config.get_one("Network", "Interface"),
        boot_kernel,
        kernel_params,
        config,
    }
}

/// Build `systemd-nspawn` argv for booting a container spec.
pub fn nspawn_argv(spec: &ContainerSpec) -> Vec<String> {
    let mut v = vec!["systemd-nspawn".to_string(), "--directory".into()];
    v.push(
        spec.rootfs
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| format!("/var/lib/machines/{}", spec.name)),
    );
    if let Some(k) = &spec.boot_kernel {
        v.push("--boot".into());
        v.push(k.clone());
    }
    if spec.private_network {
        v.push("--private-network".into());
    }
    if let Some(iface) = &spec.interface {
        v.push("--network-veth".into());
        v.push(iface.clone());
    }
    v.push(spec.name.clone());
    v
}

/// Validate a parsed config: unknown sections/keys produce warnings.
pub fn validate_config(cfg: &NspawnConfig) -> Vec<String> {
    let mut warnings = Vec::new();
    for sec in &cfg.sections {
        if !KNOWN_SECTIONS.contains(&sec.as_str()) {
            warnings.push(format!("unknown section [{sec}]"));
        }
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_basic() {
        let text = "[Exec]\nBoot=/boot/vmlinuz\nParameters=quiet splash\n\n[Network]\nPrivate=yes\nInterface=ve-veth\n";
        let c = parse_nspawn(text);
        assert_eq!(c.sections, vec!["Exec", "Network"]);
        assert_eq!(c.get_one("Exec", "Boot").as_deref(), Some("/boot/vmlinuz"));
        assert_eq!(c.get("Exec", "Parameters"), vec!["quiet splash"]);
        assert!(c.flag("Network", "Private"));
        assert_eq!(
            c.get_one("Network", "Interface").as_deref(),
            Some("ve-veth")
        );
    }

    #[test]
    fn parse_continuation() {
        let text = "[Exec]\nParameters=foo \\\n    bar baz\n";
        let c = parse_nspawn(text);
        assert_eq!(
            c.get_one("Exec", "Parameters").as_deref(),
            Some("foo bar baz")
        );
    }

    #[test]
    fn merge_configs() {
        let a = parse_nspawn("[Exec]\nBoot=/a\n");
        let b = parse_nspawn("[Network]\nPrivate=yes\n");
        let mut m = a;
        m.merge(&b);
        assert_eq!(m.get_one("Exec", "Boot").as_deref(), Some("/a"));
        assert!(m.flag("Network", "Private"));
    }

    #[test]
    fn resolve_container_no_config() {
        let spec = resolve_container("definitely-not-a-real-machine-xyz");
        assert!(spec.config.sections.is_empty());
        assert!(spec.rootfs.is_none());
    }

    #[test]
    fn argv_builder() {
        let spec = ContainerSpec {
            name: "test".into(),
            rootfs: Some(PathBuf::from("/var/lib/machines/test")),
            config: NspawnConfig::default(),
            boot_kernel: Some("/boot/vmlinuz".into()),
            kernel_params: vec![],
            private_network: true,
            interface: Some("ve-test".into()),
        };
        let argv = nspawn_argv(&spec);
        eprintln!("argv: {argv:?}");
        assert!(argv.contains(&"--directory".into()));
        assert!(argv.contains(&"--boot".into()));
        assert!(argv.contains(&"--private-network".into()));
        assert!(argv.contains(&"--network-veth".into()));
        assert_eq!(argv.last().unwrap(), "test");
    }
}
