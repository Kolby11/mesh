//! Capability-based permissions. Modules declare required and optional
//! capabilities in their manifest; core grants or denies them at load time.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::sync::Arc;

/// A dotted capability id: `shell.widget`, `service.battery.read`, …
#[derive(Debug, Clone, Hash, Eq, PartialEq, Serialize, Deserialize)]
pub struct Capability(String);

impl Capability {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn id(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PrivilegeLevel {
    /// Read-only access to services, theme, locale.
    Standard,
    /// Meaningful system interaction; confirmed at install.
    Elevated,
    /// Sensitive access; explicit opt-in with a warning.
    High,
}

impl PrivilegeLevel {
    /// Lowercase names accepted by [`PrivilegeLevel::parse`], lowest first.
    pub const NAMES: &'static [&'static str] = &["standard", "elevated", "high"];

    /// Parse the lowercase name used in manifests and contracts.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "standard" => Some(Self::Standard),
            "elevated" => Some(Self::Elevated),
            "high" => Some(Self::High),
            _ => None,
        }
    }
}

impl fmt::Display for PrivilegeLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Standard => write!(f, "standard"),
            Self::Elevated => write!(f, "elevated"),
            Self::High => write!(f, "high"),
        }
    }
}

/// The capabilities understood by this MESH build, plus the service-operation
/// permissions that installed interface contracts declare.
///
/// Host powers are closed: only this build can add one. Built-in service
/// read/control capabilities are listed explicitly because interface
/// contracts are data and their consumer capabilities must be reviewed before
/// they become runnable. Executable access uses the structured
/// `exec.argv:<program>:<json-args>` form rather than basename-derived grants.
///
/// An interface contract may additionally declare its own namespaced service
/// permissions ([`Self::with_service_permissions`]). Each must live under the
/// declaring interface's `service.<name>.` namespace, may not collide with a
/// built-in or another interface's permission, and carries an explicit
/// privilege level. They authorize consumer access to that service's
/// operations only; they never grant a host power.
#[derive(Debug, Clone, Default)]
pub struct CapabilityCatalog {
    service_permissions: Arc<BTreeMap<String, ServicePermission>>,
}

/// A consumer permission declared by an interface contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServicePermission {
    /// Canonical interface name that owns the permission.
    pub owner: String,
    pub level: PrivilegeLevel,
}

/// One declared permission as read from a contract, before validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServicePermissionDeclaration {
    pub interface: String,
    pub permission: String,
    pub level: String,
}

/// A declared permission the catalog refused, with the reason.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("interface {interface} declares service permission '{permission}': {reason}")]
pub struct ServicePermissionError {
    pub interface: String,
    pub permission: String,
    pub reason: String,
}

/// The service name that scopes an interface's permissions: `mesh.audio` →
/// `audio`, `acme.weather` → `acme.weather`.
pub fn service_permission_namespace(interface: &str) -> String {
    let name = interface.strip_prefix("mesh.").unwrap_or(interface);
    format!("service.{name}.")
}

/// Fixed host and builtin service permissions; executable argv grants are parameterized.
pub const BUILTIN_CAPABILITIES: &[(&str, PrivilegeLevel)] = &[
    ("shell.surface", PrivilegeLevel::Standard),
    ("shell.widget", PrivilegeLevel::Standard),
    ("theme.read", PrivilegeLevel::Standard),
    ("sound-theme.read", PrivilegeLevel::Standard),
    ("locale.read", PrivilegeLevel::Standard),
    ("service.audio.read", PrivilegeLevel::Standard),
    ("service.automation.read", PrivilegeLevel::Standard),
    ("service.brightness.read", PrivilegeLevel::Standard),
    ("service.bluetooth.read", PrivilegeLevel::Standard),
    ("service.composition.read", PrivilegeLevel::Standard),
    ("service.device.read", PrivilegeLevel::Standard),
    ("service.diagnostics.read", PrivilegeLevel::Standard),
    ("service.keybinds.read", PrivilegeLevel::Standard),
    ("service.media.read", PrivilegeLevel::Standard),
    ("service.network.read", PrivilegeLevel::Standard),
    ("service.packages.read", PrivilegeLevel::Standard),
    ("service.power.read", PrivilegeLevel::Standard),
    ("service.settings.read", PrivilegeLevel::Standard),
    ("service.wm.read", PrivilegeLevel::Standard),
    ("service.session-lock.read", PrivilegeLevel::Standard),
    ("exec.launch-app", PrivilegeLevel::Elevated),
    ("exec.open-path", PrivilegeLevel::Elevated),
    ("exec.locale", PrivilegeLevel::Elevated),
    ("shell.clipboard.write", PrivilegeLevel::Elevated),
    ("shell.drag.send", PrivilegeLevel::Elevated),
    ("shell.drag.receive", PrivilegeLevel::Elevated),
    ("shell.notification", PrivilegeLevel::Elevated),
    ("fs.write", PrivilegeLevel::Elevated),
    ("pipewire.observe", PrivilegeLevel::Elevated),
    ("pipewire.control", PrivilegeLevel::Elevated),
    ("wayland.observe", PrivilegeLevel::Elevated),
    ("wayland.inhibit_idle", PrivilegeLevel::Elevated),
    ("net.netlink", PrivilegeLevel::Elevated),
    ("net.http", PrivilegeLevel::Elevated),
    ("service.audio.control", PrivilegeLevel::Elevated),
    ("service.automation.control", PrivilegeLevel::Elevated),
    ("service.brightness.control", PrivilegeLevel::Elevated),
    ("service.bluetooth.control", PrivilegeLevel::Elevated),
    ("service.composition.control", PrivilegeLevel::Elevated),
    ("service.debug.control", PrivilegeLevel::Elevated),
    ("service.debug.read", PrivilegeLevel::Elevated),
    ("service.diagnostics.control", PrivilegeLevel::Elevated),
    ("service.keybinds.control", PrivilegeLevel::Elevated),
    ("service.media.control", PrivilegeLevel::Elevated),
    ("service.network.control", PrivilegeLevel::Elevated),
    ("service.packages.control", PrivilegeLevel::Elevated),
    ("service.settings.control", PrivilegeLevel::Elevated),
    ("service.theme.control", PrivilegeLevel::Elevated),
    ("service.wm.control", PrivilegeLevel::Elevated),
    ("service.notifications.post", PrivilegeLevel::Elevated),
    ("service.notifications.manage", PrivilegeLevel::Elevated),
    ("service.session-lock.control", PrivilegeLevel::Elevated),
    ("service.session-lock.authenticate", PrivilegeLevel::Elevated),
    ("service.capture.read", PrivilegeLevel::Standard),
    ("service.capture.stop", PrivilegeLevel::Elevated),
    ("service.capture.control", PrivilegeLevel::High),
    ("service.auth-agent.read", PrivilegeLevel::Elevated),
    ("service.auth-agent.respond", PrivilegeLevel::Elevated),
    ("exec.command", PrivilegeLevel::High),
    ("service.automation.consent", PrivilegeLevel::High),
    ("shell.screenshot", PrivilegeLevel::High),
    ("net.socket", PrivilegeLevel::High),
    ("locale.write", PrivilegeLevel::High),
];

impl CapabilityCatalog {
    /// The closed build catalog, with no interface-declared permissions.
    pub fn builtin() -> Self {
        Self::default()
    }

    /// Extend the catalog with interface-declared service permissions.
    ///
    /// Invalid declarations are skipped and returned: a bad declaration in
    /// one interface must not deny unrelated modules their grants.
    pub fn with_service_permissions<I>(
        mut self,
        declarations: I,
    ) -> (Self, Vec<ServicePermissionError>)
    where
        I: IntoIterator<Item = ServicePermissionDeclaration>,
    {
        let mut permissions = (*self.service_permissions).clone();
        let mut errors = Vec::new();
        for declaration in declarations {
            let refuse = |reason: String| ServicePermissionError {
                interface: declaration.interface.clone(),
                permission: declaration.permission.clone(),
                reason,
            };
            let namespace = service_permission_namespace(&declaration.interface);
            let operation = declaration.permission.strip_prefix(namespace.as_str());
            let error = if !operation.is_some_and(valid_permission_operation) {
                Some(refuse(format!(
                    "it must be `{namespace}<operation>` with a lowercase operation name"
                )))
            } else if Self::builtin_level(&declaration.permission).is_some() {
                Some(refuse("it collides with a built-in capability".into()))
            } else if let Some(existing) = permissions.get(&declaration.permission)
                && existing.owner != declaration.interface
            {
                Some(refuse(format!("it is already owned by {}", existing.owner)))
            } else {
                match PrivilegeLevel::parse(&declaration.level) {
                    Some(level) => {
                        permissions.insert(
                            declaration.permission.clone(),
                            ServicePermission {
                                owner: declaration.interface.clone(),
                                level,
                            },
                        );
                        None
                    }
                    None => Some(refuse(format!(
                        "privilege level '{}' is not standard, elevated, or high",
                        declaration.level
                    ))),
                }
            };
            errors.extend(error);
        }
        self.service_permissions = Arc::new(permissions);
        (self, errors)
    }

    /// Interface-declared permissions in this catalog, by name.
    pub fn service_permissions(&self) -> &BTreeMap<String, ServicePermission> {
        &self.service_permissions
    }

    fn privilege_level(&self, id: &str) -> Option<PrivilegeLevel> {
        Self::builtin_level(id).or_else(|| {
            self.service_permissions
                .get(id)
                .map(|permission| permission.level)
        })
    }

    fn builtin_level(id: &str) -> Option<PrivilegeLevel> {
        if parse_process_observe_capability(id).is_some() {
            return Some(PrivilegeLevel::Elevated);
        }
        if id.starts_with("exec.argv:") && parse_exec_argv_capability(id).is_some() {
            return Some(PrivilegeLevel::High);
        }
        if parse_exec_stdin_capability(id).is_some() {
            return Some(PrivilegeLevel::High);
        }
        if let Some(grant) = parse_dbus_call_capability(id) {
            return Some(if grant.system {
                PrivilegeLevel::High
            } else {
                PrivilegeLevel::Elevated
            });
        }
        if let Some(grant) = parse_dbus_own_capability(id) {
            return Some(if grant.system {
                PrivilegeLevel::High
            } else {
                PrivilegeLevel::Elevated
            });
        }
        // System services hold machine state and enforce their own policy;
        // session services hold the user's personal data.
        if let Some(grant) = parse_dbus_read_capability(id) {
            return Some(scoped_dbus_level(grant.system));
        }
        if let Some(grant) = parse_dbus_subscribe_capability(id) {
            return Some(scoped_dbus_level(grant.system));
        }
        if let Some((access, pattern)) = parse_fs_capability(id) {
            return Some(match access {
                FsAccess::Write => PrivilegeLevel::Elevated,
                FsAccess::Read | FsAccess::Watch => {
                    if pattern.is_broad() {
                        PrivilegeLevel::Elevated
                    } else {
                        PrivilegeLevel::Standard
                    }
                }
            });
        }
        if parse_env_read_capability(id).is_some() {
            return Some(PrivilegeLevel::Standard);
        }
        BUILTIN_CAPABILITIES
            .iter()
            .find_map(|(known, level)| (*known == id).then_some(*level))
    }

    pub fn validate(&self, id: &str) -> Result<PrivilegeLevel, CapabilityPolicyError> {
        if let Some((program, arguments)) = parse_exec_argv_capability(id)
            && let Some(reason) = exec_argv_grant_error(&program, arguments.as_deref())
        {
            return Err(CapabilityPolicyError::UnsafeExecGrant {
                module_id: String::new(),
                capability: id.to_string(),
                reason,
            });
        }
        if let Some((program, arguments)) = parse_exec_stdin_capability(id)
            && let Some(reason) = exec_stdin_grant_error(&program, &arguments)
        {
            return Err(CapabilityPolicyError::UnsafeExecGrant {
                module_id: String::new(),
                capability: id.to_string(),
                reason,
            });
        }
        self.privilege_level(id)
            .ok_or_else(|| CapabilityPolicyError::UnknownCapability {
                module_id: String::new(),
                capability: id.to_string(),
            })
    }

    /// Build one runtime capability proof after checking that the id belongs
    /// to the closed host catalog.
    pub fn capability(&self, id: &str) -> Result<Capability, CapabilityPolicyError> {
        self.validate(id)?;
        Ok(Capability::new(id))
    }

    /// Build a runtime capability proof set from ids validated by this closed
    /// catalog. Activation normally uses `EffectiveCapabilities` instead;
    /// this path is for host-owned requests that are not module activations.
    pub fn capability_set<I, S>(&self, ids: I) -> Result<CapabilitySet, CapabilityPolicyError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let ids = ids.into_iter().map(Into::into).collect::<Vec<_>>();
        for id in &ids {
            self.validate(id)?;
        }
        Ok(CapabilitySet::from_validated_ids(ids))
    }
}

fn valid_permission_operation(operation: &str) -> bool {
    !operation.is_empty()
        && operation.split('.').all(|segment| {
            !segment.is_empty()
                && segment
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        })
}

/// The exact executable basename permitted for same-user PID and exit observation.
pub fn parse_process_observe_capability(value: &str) -> Option<&str> {
    let name = value.strip_prefix("process.observe:")?;
    (!matches!(name, "" | "." | "..")
        && name.len() <= 255
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || b"+.-_".contains(&c)))
        .then_some(name)
}

/// Split an `exec.argv:<program>:<json-args>` grant. `None` arguments means
/// the grant allows any argument list (`*` in place of the array).
pub fn parse_exec_argv_capability(value: &str) -> Option<(String, Option<Vec<String>>)> {
    let specification = value.strip_prefix("exec.argv:")?;
    let (program, arguments) = specification.split_once(':')?;
    if program.is_empty() || program.contains('\0') || arguments.is_empty() {
        return None;
    }
    let arguments = if arguments == "*" {
        None
    } else {
        Some(serde_json::from_str::<Vec<String>>(arguments).ok()?)
    };
    Some((program.to_string(), arguments))
}

/// Split an `exec.stdin:<program>:<json-args>` grant: running that command
/// line with bytes the module writes to its standard input. Unlike
/// `exec.argv`, the argument list cannot be left open.
pub fn parse_exec_stdin_capability(value: &str) -> Option<(String, Vec<String>)> {
    let specification = value.strip_prefix("exec.stdin:")?;
    let (program, arguments) = specification.split_once(':')?;
    if program.is_empty() || program.contains('\0') {
        return None;
    }
    Some((program.to_string(), serde_json::from_str(arguments).ok()?))
}

/// A `dbus.call:<bus>:<destination>:<interface>[:<member>[:<property>]]`
/// grant: method calls on one interface (optionally scoped to one member or
/// property), at one bus name or (`*`) at any name on that bus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbusCallGrant {
    pub system: bool,
    /// `None` permits any destination, for per-client services such as
    /// StatusNotifier items that live at unpredictable unique names.
    pub destination: Option<String>,
    pub interface: String,
    pub member: Option<String>,
    pub property: Option<String>,
}

impl DbusCallGrant {
    pub fn permits(&self, system: bool, destination: &str, interface: &str) -> bool {
        self.member.is_none()
            && self.property.is_none()
            && self.system == system
            && self.interface == interface
            && self
                .destination
                .as_deref()
                .is_none_or(|granted| granted == destination)
    }

    pub fn permits_call(
        &self,
        system: bool,
        destination: &str,
        interface: &str,
        member: &str,
        property_interface: Option<&str>,
        property_name: Option<&str>,
    ) -> bool {
        if self.system != system
            || !self
                .destination
                .as_deref()
                .is_none_or(|granted| granted == destination)
        {
            return false;
        }
        let Some(granted_member) = self.member.as_deref() else {
            return self.interface == interface;
        };
        let is_prop_op = matches!(member, "Get" | "GetAll" | "Set");
        let matches_prop_member = granted_member == member
            || matches!(
                (granted_member, member),
                ("Properties.Get", "Get")
                    | ("Properties.GetAll", "GetAll")
                    | ("Properties.Set", "Set")
            );
        match self.property.as_deref() {
            None => {
                (self.interface == interface && granted_member == member)
                    || (interface == DBUS_PROPERTIES_INTERFACE
                        && is_prop_op
                        && property_interface == Some(self.interface.as_str())
                        && matches_prop_member)
            }
            Some(granted_prop) => {
                if self.interface == DBUS_PROPERTIES_INTERFACE && is_prop_op && granted_member == member {
                    property_interface == Some(granted_prop)
                } else {
                    interface == DBUS_PROPERTIES_INTERFACE
                        && is_prop_op
                        && property_interface == Some(self.interface.as_str())
                        && matches_prop_member
                        && (granted_prop == "*" || property_name == Some(granted_prop))
                }
            }
        }
    }
}

fn dbus_member_name(name: &str) -> bool {
    let check = name
        .strip_prefix("Properties.")
        .filter(|m| matches!(*m, "Get" | "GetAll" | "Set"))
        .unwrap_or(name);
    !check.is_empty()
        && check.len() <= 255
        && !check.starts_with(|c: char| c.is_ascii_digit())
        && check
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn dbus_property_scope(name: &str, on_properties_iface: bool) -> bool {
    if name == "*" {
        return !on_properties_iface;
    }
    if on_properties_iface {
        return dbus_dotted_name(name, false);
    }
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub fn parse_dbus_call_capability(value: &str) -> Option<DbusCallGrant> {
    let mut parts = value.strip_prefix("dbus.call:")?.split(':');
    let system = match parts.next()? {
        "system" => true,
        "session" => false,
        _ => return None,
    };
    let destination = match parts.next()? {
        "*" => None,
        name if dbus_dotted_name(name, true) => Some(name.to_string()),
        _ => return None,
    };
    let interface = parts.next()?;
    if !dbus_dotted_name(interface, false) {
        return None;
    }
    let member = match parts.next() {
        Some(member) => {
            if !dbus_member_name(member) {
                return None;
            }
            Some(member.to_string())
        }
        None => None,
    };
    let property = match parts.next() {
        Some(prop) => {
            if !dbus_property_scope(prop, interface == DBUS_PROPERTIES_INTERFACE) {
                return None;
            }
            Some(prop.to_string())
        }
        None => None,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(DbusCallGrant {
        system,
        destination,
        interface: interface.to_string(),
        member,
        property,
    })
}

fn scoped_dbus_level(system: bool) -> PrivilegeLevel {
    if system {
        PrivilegeLevel::Standard
    } else {
        PrivilegeLevel::Elevated
    }
}

/// A short plain-language description of what a grant lets a module do, for
/// install review and permission listings. Unknown ids describe themselves.
pub fn describe_capability(id: &str) -> String {
    if let Some(program) = parse_process_observe_capability(id) {
        return format!("observe your `{program}` process IDs and exits");
    }
    let bus = |system: bool| if system { "system" } else { "session" };
    if let Some((program, arguments)) = parse_exec_argv_capability(id) {
        return match arguments {
            None => format!("run `{program}` with any arguments"),
            Some(arguments) if arguments.is_empty() => format!("run `{program}`"),
            Some(arguments) => format!("run `{program} {}`", arguments.join(" ")),
        };
    }
    if let Some((program, arguments)) = parse_exec_stdin_capability(id) {
        let command = [vec![program], arguments].concat().join(" ");
        return format!("run `{command}` and send it input");
    }
    if let Some(grant) = parse_dbus_read_capability(id) {
        return format!(
            "read {} properties from {} ({} bus)",
            grant.interface,
            grant.destination,
            bus(grant.system)
        );
    }
    if let Some(grant) = parse_dbus_subscribe_capability(id) {
        return match grant.interface {
            Some(interface) => format!(
                "watch {interface} signals from any service ({} bus)",
                bus(grant.system)
            ),
            None => format!(
                "watch {} for changes ({} bus)",
                grant.sender,
                bus(grant.system)
            ),
        };
    }
    if let Some(grant) = parse_dbus_call_capability(id) {
        let destination = grant.destination.as_deref().unwrap_or("any service");
        return match (&grant.member, &grant.property) {
            (Some(member), Some(property)) => format!(
                "call {}.{} ({property}) on {destination} ({} bus)",
                grant.interface,
                member,
                bus(grant.system)
            ),
            (Some(member), None) => format!(
                "call {}.{} on {destination} ({} bus)",
                grant.interface,
                member,
                bus(grant.system)
            ),
            (None, _) => format!(
                "call {} methods on {destination} ({} bus)",
                grant.interface,
                bus(grant.system)
            ),
        };
    }
    if let Some(grant) = parse_dbus_own_capability(id) {
        return format!("provide the {} service ({} bus)", grant.name, bus(grant.system));
    }
    if let Some(var) = parse_env_read_capability(id) {
        return format!("read the {var} environment variable");
    }
    if let Some((access, _)) = parse_fs_capability(id) {
        let pattern = id.split_once(':').map_or("", |(_, pattern)| pattern);
        return match access {
            FsAccess::Read => format!("read files matching {pattern}"),
            FsAccess::Watch => format!("watch files matching {pattern} for changes"),
            FsAccess::Write => format!("write files matching {pattern}"),
        };
    }
    let fixed = match id {
        "exec.command" => "run any command",
        "exec.launch-app" => "launch applications",
        "exec.open-path" => "open files and links with their default application",
        "exec.locale" => "run commands in another language",
        "fs.write" => "write files",
        "net.http" => "make web requests",
        "net.socket" => "connect to local sockets",
        "net.netlink" => "observe network interfaces",
        "pipewire.observe" => "observe audio devices and streams",
        "pipewire.control" => "control audio devices, volumes, and defaults",
        "wayland.observe" => "observe open windows",
        "wayland.inhibit_idle" => "delay idle actions such as screen locking",
        "shell.surface" => "show shell surfaces",
        "shell.widget" => "show widgets",
        "shell.clipboard.write" => "write to the clipboard",
        "shell.drag.send" => "drag text and file references to other applications",
        "shell.drag.receive" => "receive dropped text and file references",
        "shell.notification" => "show notifications",
        "shell.screenshot" => "capture the screen",
        "theme.read" => "read the theme",
        "sound-theme.read" => "read the active sound theme and check sound files",
        "locale.read" => "read the display language",
        "locale.write" => "change the display language",
        "service.automation.read" => "see which programs may automate the shell",
        "service.automation.control" => "revoke programs' access to the shell",
        "service.automation.consent" => "decide which programs may automate the shell",
        "service.session-lock.read" => "read whether the session is locked",
        "service.session-lock.control" => "lock the session",
        "service.session-lock.authenticate" => "check your password to unlock the session",
        "service.capture.read" => "see when MESH shares a window",
        "service.capture.stop" => "stop the active window preview",
        "service.capture.control" => "ask to preview one window you choose",
        "service.auth-agent.read" => "read which program asks for administrator access",
        "service.auth-agent.respond" => "show the dialog that grants administrator access",
        _ => "",
    };
    if !fixed.is_empty() {
        return fixed.to_string();
    }
    if let Some(rest) = id.strip_prefix("service.") {
        if let Some(service) = rest.strip_suffix(".read") {
            return format!("read {} status", service.replace('.', " "));
        }
        if let Some(service) = rest.strip_suffix(".control") {
            return format!("control {}", service.replace('.', " "));
        }
        if let Some((service, operation)) = rest.rsplit_once('.') {
            return format!("{}: {}", service.replace('.', " "), operation.replace(['_', '-'], " "));
        }
    }
    id.to_string()
}

/// A `dbus.read:<bus>:<destination>:<interface>` grant: reading the
/// properties of one interface at a bus name (`Properties.Get`/`GetAll`)
/// and introspecting its objects. `*` permits dynamic names for that interface.
/// It permits no other call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbusReadGrant {
    pub system: bool,
    pub destination: String,
    pub interface: String,
}

pub const DBUS_PROPERTIES_INTERFACE: &str = "org.freedesktop.DBus.Properties";
pub const DBUS_INTROSPECTABLE_INTERFACE: &str = "org.freedesktop.DBus.Introspectable";

impl DbusReadGrant {
    /// Whether a call is a read this grant covers. `property_interface` is the
    /// first argument of a `Properties` call.
    pub fn permits(
        &self,
        system: bool,
        destination: &str,
        interface: &str,
        member: &str,
        property_interface: Option<&str>,
    ) -> bool {
        if self.system != system || (self.destination != "*" && self.destination != destination) {
            return false;
        }
        match (interface, member) {
            (DBUS_PROPERTIES_INTERFACE, "Get" | "GetAll") => {
                property_interface == Some(self.interface.as_str())
            }
            (DBUS_INTROSPECTABLE_INTERFACE, "Introspect") => true,
            _ => false,
        }
    }
}

pub fn parse_dbus_read_capability(value: &str) -> Option<DbusReadGrant> {
    let mut parts = value.strip_prefix("dbus.read:")?.splitn(3, ':');
    let system = parse_bus(parts.next()?)?;
    let destination = parts.next()?;
    let interface = parts.next()?;
    ((destination == "*" || dbus_dotted_name(destination, true))
        && dbus_dotted_name(interface, false))
    .then(|| DbusReadGrant {
        system,
        destination: destination.to_string(),
        interface: interface.to_string(),
    })
}

/// A `dbus.subscribe:<bus>:<sender>` grant observes one well-known bus name.
/// `dbus.subscribe:<bus>:*:<interface>` observes dynamic clients only through
/// filters naming that exact interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbusSubscribeGrant {
    pub system: bool,
    pub sender: String,
    pub interface: Option<String>,
}

impl DbusSubscribeGrant {
    pub fn permits(&self, system: bool, sender: &str) -> bool {
        self.permits_filter(system, sender, None)
    }

    pub fn permits_filter(&self, system: bool, sender: &str, interface: Option<&str>) -> bool {
        self.system == system
            && (self.sender == sender || self.sender == "*")
            && self
                .interface
                .as_deref()
                .is_none_or(|required| interface == Some(required))
    }
}

pub fn parse_dbus_subscribe_capability(value: &str) -> Option<DbusSubscribeGrant> {
    let (bus, target) = value.strip_prefix("dbus.subscribe:")?.split_once(':')?;
    let system = parse_bus(bus)?;
    let (sender, interface) = if let Some(interface) = target.strip_prefix("*:") {
        if !dbus_dotted_name(interface, false) {
            return None;
        }
        ("*", Some(interface.to_string()))
    } else {
        if !dbus_dotted_name(target, true) {
            return None;
        }
        (target, None)
    };
    Some(DbusSubscribeGrant {
        system,
        sender: sender.to_string(),
        interface,
    })
}

fn parse_bus(bus: &str) -> Option<bool> {
    match bus {
        "system" => Some(true),
        "session" => Some(false),
        _ => None,
    }
}

/// Which file operation an `fs.*` path grant covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsAccess {
    Read,
    Watch,
    Write,
}

/// An absolute path pattern from an `fs.read:` or `fs.watch:` grant. A
/// leading `~/` is the user's home directory; `*` matches within one path
/// segment and a `**` segment matches any number of segments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathPattern {
    home: bool,
    segments: Vec<String>,
}

impl PathPattern {
    pub fn parse(pattern: &str) -> Option<Self> {
        let (home, rest) = match pattern.strip_prefix("~/") {
            Some(rest) => (true, rest),
            None => (false, pattern.strip_prefix('/')?),
        };
        let segments = rest.split('/').map(str::to_string).collect::<Vec<_>>();
        let valid = segments.iter().all(|segment| {
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && !segment.contains('\0')
                && (segment == "**" || !segment.contains("**"))
        });
        valid.then_some(Self { home, segments })
    }

    /// Whether the pattern reaches everywhere under `/` or the home directory.
    pub fn is_broad(&self) -> bool {
        self.home || self.segments.first().is_some_and(|segment| segment == "**")
    }

    /// Whether `path` matches. `path` must be absolute; it is matched as
    /// written, after dropping empty and `.` segments, and a `..` segment
    /// never matches. `home` resolves a `~/` pattern; without it the pattern
    /// matches nothing.
    pub fn matches(&self, path: &str, home: Option<&str>) -> bool {
        let Some(path) = path.strip_prefix('/') else {
            return false;
        };
        let path = path
            .split('/')
            .filter(|segment| !segment.is_empty() && *segment != ".")
            .collect::<Vec<_>>();
        if path.contains(&"..") {
            return false;
        }
        let mut pattern = Vec::new();
        if self.home {
            let Some(home) = home.and_then(|home| home.strip_prefix('/')) else {
                return false;
            };
            pattern.extend(home.split('/').filter(|segment| !segment.is_empty()));
        }
        pattern.extend(self.segments.iter().map(String::as_str));
        glob_segments(&pattern, &path)
    }
}

fn glob_segments(pattern: &[&str], path: &[&str]) -> bool {
    wildcard_match(
        pattern,
        path,
        |segment| *segment == "**",
        |pattern, text| glob_segment(pattern, text),
    )
}

fn glob_segment(pattern: &str, text: &str) -> bool {
    if !pattern.contains('*') {
        return pattern == text;
    }
    // A UTF-8 literal cannot begin at a continuation byte, so byte retries
    // preserve the character-boundary semantics of substring matching.
    wildcard_match(
        pattern.as_bytes(),
        text.as_bytes(),
        |byte| *byte == b'*',
        |a, b| a == b,
    )
}

// Only the most recent wildcard needs retrying: it can absorb anything an
// earlier wildcard could consume. Each retry advances the input, bounding
// comparisons by pattern length times input length without recursion.
fn wildcard_match<T>(
    pattern: &[T],
    text: &[T],
    is_star: impl Fn(&T) -> bool,
    equal: impl Fn(&T, &T) -> bool,
) -> bool {
    let (mut pattern_index, mut text_index) = (0, 0);
    let mut retry = None;
    while text_index < text.len() {
        if pattern_index < pattern.len() && is_star(&pattern[pattern_index]) {
            pattern_index += 1;
            retry = Some((pattern_index, text_index));
        } else if pattern_index < pattern.len() && equal(&pattern[pattern_index], &text[text_index])
        {
            pattern_index += 1;
            text_index += 1;
        } else if let Some((after_star, consumed)) = retry {
            text_index = consumed + 1;
            pattern_index = after_star;
            retry = Some((after_star, text_index));
        } else {
            return false;
        }
    }
    pattern[pattern_index..].iter().all(is_star)
}

/// Split an `fs.read:<pattern>`, `fs.watch:<pattern>`, or `fs.write:<pattern>` grant.
pub fn parse_fs_capability(value: &str) -> Option<(FsAccess, PathPattern)> {
    let (access, pattern) = if let Some(pattern) = value.strip_prefix("fs.read:") {
        (FsAccess::Read, pattern)
    } else if let Some(pattern) = value.strip_prefix("fs.watch:") {
        (FsAccess::Watch, pattern)
    } else {
        (FsAccess::Write, value.strip_prefix("fs.write:")?)
    };
    Some((access, PathPattern::parse(pattern)?))
}

/// Split an `env.read:<VAR>` grant.
pub fn parse_env_read_capability(value: &str) -> Option<&str> {
    let var = value.strip_prefix("env.read:")?;
    let valid = !var.is_empty()
        && !var.starts_with(|c: char| c.is_ascii_digit())
        && var.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    valid.then_some(var)
}

/// A `dbus.own:<bus>:<name>` grant: owning one well-known name and exporting
/// an object under it with `mesh.dbus_serve`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbusOwnGrant {
    pub system: bool,
    pub name: String,
}

pub fn parse_dbus_own_capability(value: &str) -> Option<DbusOwnGrant> {
    let (bus, name) = value.strip_prefix("dbus.own:")?.split_once(':')?;
    let system = match bus {
        "system" => true,
        "session" => false,
        _ => return None,
    };
    dbus_dotted_name(name, true).then(|| DbusOwnGrant {
        system,
        name: name.to_string(),
    })
}

/// D-Bus well-known bus names and interface names: two or more dot-separated
/// elements of `[A-Za-z0-9_]` (bus names also allow `-`), none starting with a
/// digit, at most 255 bytes.
fn dbus_dotted_name(name: &str, bus_name: bool) -> bool {
    let elements = name.split('.').collect::<Vec<_>>();
    name.len() <= 255
        && elements.len() >= 2
        && elements.iter().all(|element| {
            !element.is_empty()
                && !element.starts_with(|c: char| c.is_ascii_digit())
                && element
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || (bus_name && c == '-'))
        })
}

/// Whether an in-argument `*` of an `exec.argv` grant may match `c`. The set
/// excludes whitespace, quotes, brackets and separators, so a wildcard cannot
/// end the literal it sits in: a Lua string, a shell word, or a socat address.
pub fn exec_argv_glob_char_allowed(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '@' | ':' | '+' | '=' | '-')
}

/// Shells whose `-c` script is fixed text; positional arguments after it are
/// data, so a whole-argument `*` there cannot change the program.
const EXEC_SHELLS: &[&str] = &["sh", "bash", "dash", "zsh", "ksh", "mksh", "ash", "fish"];

/// Programs that interpret an argument as code or run another program named by
/// one. A wildcard anywhere in their arguments grants arbitrary execution.
const EXEC_INTERPRETERS: &[&str] = &[
    "env",
    "xargs",
    "sudo",
    "doas",
    "pkexec",
    "nice",
    "nohup",
    "timeout",
    "setsid",
    "stdbuf",
    "busybox",
    "awk",
    "gawk",
    "mawk",
    "nawk",
    "sed",
    "find",
    "perl",
    "ruby",
    "node",
    "deno",
    "bun",
    "php",
    "lua",
    "luajit",
    "tclsh",
    "osascript",
];
const EXEC_INTERPRETER_PREFIXES: &[&str] = &["python", "perl", "ruby", "lua", "node", "php"];

fn interprets_code(program: &str) -> bool {
    EXEC_SHELLS.contains(&program)
        || EXEC_INTERPRETERS.contains(&program)
        || EXEC_INTERPRETER_PREFIXES
            .iter()
            .any(|prefix| program.starts_with(prefix))
}

fn program_name(program: &str) -> &str {
    std::path::Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(program)
}

/// Why an `exec.stdin` grant is too broad to accept, or `None` when it is
/// acceptable. A program that interprets code may read it from its input, so
/// it cannot be granted input whatever its arguments are.
pub fn exec_stdin_grant_error(program: &str, arguments: &[String]) -> Option<String> {
    let name = program_name(program);
    if interprets_code(name) {
        return Some(format!("{name} interprets code; it cannot be sent input"));
    }
    exec_argv_grant_error(program, Some(arguments))
}

/// Why an `exec.argv` grant is too broad to accept, or `None` when it is
/// acceptable. A grant is rejected when a wildcard reaches code: any wildcard
/// for an interpreter, or for a shell anything but whole-argument `*`
/// positional values after an exact `-c` script.
pub fn exec_argv_grant_error(program: &str, arguments: Option<&[String]>) -> Option<String> {
    let name = program_name(program);
    let shell = EXEC_SHELLS.contains(&name);
    if !interprets_code(name) {
        return None;
    }
    let Some(arguments) = arguments else {
        return Some(format!(
            "{name} interprets code; it cannot allow any argument list"
        ));
    };
    let first_data_argument = if shell {
        arguments
            .iter()
            .position(|argument| argument == "-c")
            .map(|index| index + 2)
            .unwrap_or(arguments.len())
    } else {
        arguments.len()
    };
    for (index, argument) in arguments.iter().enumerate() {
        if !argument.contains('*') {
            continue;
        }
        if index >= first_data_argument && argument == "*" {
            continue;
        }
        return Some(if shell {
            format!(
                "{name} interprets code; a wildcard may only be a whole positional argument \
                 after an exact -c script"
            )
        } else {
            format!("{name} interprets code; its arguments cannot contain wildcards")
        });
    }
    None
}

/// The immutable result of resolving a module's declarations against user
/// approvals. Only this value should cross the activation boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveCapabilities {
    granted: BTreeSet<String>,
}

impl EffectiveCapabilities {
    pub fn granted_ids(&self) -> impl Iterator<Item = &str> {
        self.granted.iter().map(String::as_str)
    }

    /// Adapt the immutable policy result to the runtime's capability proof
    /// container. The runtime receives only the resolved grant set.
    pub fn into_capability_set(&self) -> CapabilitySet {
        CapabilitySet::from_validated_ids(self.granted.iter().cloned())
    }
}

/// Persisted decisions and the catalog-backed resolver used at activation.
#[derive(Debug, Clone, Default)]
pub struct CapabilityPolicy {
    catalog: CapabilityCatalog,
    approvals: BTreeMap<String, BTreeSet<String>>,
}

impl CapabilityPolicy {
    pub fn from_approvals<I>(approvals: I) -> Self
    where
        I: IntoIterator<Item = (String, Vec<String>)>,
    {
        let approvals = approvals
            .into_iter()
            .map(|(module_id, capabilities)| {
                (module_id, capabilities.into_iter().collect::<BTreeSet<_>>())
            })
            .collect();
        Self {
            catalog: CapabilityCatalog::builtin(),
            approvals,
        }
    }

    pub fn resolve(
        &self,
        module_id: &str,
        required: &[String],
        optional: &[String],
    ) -> Result<EffectiveCapabilities, CapabilityPolicyError> {
        self.resolve_in(&self.catalog, module_id, required, optional)
    }

    /// Resolve against a catalog that includes the active graph's
    /// interface-declared service permissions.
    pub fn resolve_in(
        &self,
        catalog: &CapabilityCatalog,
        module_id: &str,
        required: &[String],
        optional: &[String],
    ) -> Result<EffectiveCapabilities, CapabilityPolicyError> {
        let required = normalize_declarations(catalog, module_id, required)?;
        let optional = normalize_declarations(catalog, module_id, optional)?;
        let approved = self.approvals.get(module_id);

        let missing_required = required
            .iter()
            .filter(|capability| !approved.is_some_and(|set| set.contains(*capability)))
            .cloned()
            .collect::<Vec<_>>();
        if !missing_required.is_empty() {
            return Err(CapabilityPolicyError::MissingRequiredApproval {
                module_id: module_id.to_string(),
                capabilities: missing_required,
            });
        }

        let mut granted = required.clone();
        granted.extend(
            optional
                .iter()
                .filter(|capability| approved.is_some_and(|set| set.contains(*capability)))
                .cloned(),
        );
        Ok(EffectiveCapabilities { granted })
    }
}

fn normalize_declarations(
    catalog: &CapabilityCatalog,
    module_id: &str,
    declarations: &[String],
) -> Result<BTreeSet<String>, CapabilityPolicyError> {
    let mut normalized = BTreeSet::new();
    for capability in declarations {
        if capability.trim() != capability || capability.is_empty() {
            return Err(CapabilityPolicyError::InvalidCapability {
                module_id: module_id.to_string(),
                capability: capability.clone(),
            });
        }
        catalog
            .validate(capability)
            .map_err(|error| error.with_module(module_id))?;
        normalized.insert(capability.clone());
    }
    Ok(normalized)
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CapabilityPolicyError {
    #[error("module '{module_id}' requests unknown capability '{capability}'")]
    UnknownCapability {
        module_id: String,
        capability: String,
    },
    #[error("module '{module_id}' declares malformed capability '{capability}'")]
    InvalidCapability {
        module_id: String,
        capability: String,
    },
    #[error("module '{module_id}' declares unsafe executable grant '{capability}': {reason}")]
    UnsafeExecGrant {
        module_id: String,
        capability: String,
        reason: String,
    },
    #[error("module '{module_id}' is missing approval for required capabilities: {capabilities:?}")]
    MissingRequiredApproval {
        module_id: String,
        capabilities: Vec<String>,
    },
}

impl CapabilityPolicyError {
    fn with_module(self, module_id: &str) -> Self {
        match self {
            Self::UnknownCapability { capability, .. } => Self::UnknownCapability {
                module_id: module_id.to_string(),
                capability,
            },
            Self::UnsafeExecGrant {
                capability, reason, ..
            } => Self::UnsafeExecGrant {
                module_id: module_id.to_string(),
                capability,
                reason,
            },
            other => other,
        }
    }
}

/// A snapshot of resolved grants. Callbacks for the same activation share
/// the proof. Construct a new set after a policy change.
#[derive(Debug, Clone, Default)]
pub struct CapabilitySet {
    granted: Arc<HashSet<Capability>>,
}

impl CapabilitySet {
    /// Construct a proof set for an already-resolved grant list.
    ///
    /// Production activation must use `EffectiveCapabilities::into_capability_set`
    /// and host-owned requests must use `CapabilityCatalog::capability_set`.
    /// This immutable adapter remains public for runtime fixtures and external
    /// integrations that already receive resolved grants.
    pub fn from_ids<I>(ids: I) -> Self
    where
        I: IntoIterator,
        I::Item: Into<String>,
    {
        Self::from_validated_ids(ids.into_iter().map(Into::into))
    }

    fn from_validated_ids<I>(ids: I) -> Self
    where
        I: IntoIterator<Item = String>,
    {
        Self {
            granted: Arc::new(ids.into_iter().map(Capability::new).collect()),
        }
    }

    pub fn is_granted(&self, capability: &Capability) -> bool {
        self.granted.contains(capability)
    }

    pub fn granted(&self) -> &HashSet<Capability> {
        &self.granted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_dbus_signal_grants_require_the_declared_interface() {
        let grant =
            parse_dbus_subscribe_capability("dbus.subscribe:session:*:org.kde.StatusNotifierItem")
                .unwrap();
        assert!(grant.permits_filter(false, ":1.20", Some("org.kde.StatusNotifierItem")));
        assert!(!grant.permits_filter(false, ":1.20", None));
        assert!(!grant.permits_filter(false, ":1.20", Some("org.secret.Messages")));
        assert!(!grant.permits_filter(true, ":1.20", Some("org.kde.StatusNotifierItem")));
        assert!(parse_dbus_subscribe_capability("dbus.subscribe:session:*").is_none());
        let read =
            parse_dbus_read_capability("dbus.read:session:*:org.kde.StatusNotifierItem").unwrap();
        assert!(read.permits(
            false,
            ":1.20",
            DBUS_PROPERTIES_INTERFACE,
            "GetAll",
            Some("org.kde.StatusNotifierItem")
        ));
        assert!(!read.permits(
            false,
            ":1.20",
            DBUS_PROPERTIES_INTERFACE,
            "GetAll",
            Some("org.secret.Messages")
        ));
        assert!(!read.permits(
            false,
            ":1.20",
            DBUS_PROPERTIES_INTERFACE,
            "Set",
            Some("org.kde.StatusNotifierItem")
        ));
    }

    #[test]
    fn scoped_dbus_reads_and_subscriptions_name_one_service() {
        let catalog = CapabilityCatalog::builtin();
        assert_eq!(
            catalog.validate("dbus.read:system:org.freedesktop.UPower:org.freedesktop.UPower.Device"),
            Ok(PrivilegeLevel::Standard)
        );
        assert_eq!(
            catalog.validate("dbus.subscribe:session:org.mpris.MediaPlayer2.spotify"),
            Ok(PrivilegeLevel::Elevated)
        );
        for invalid in [
            "dbus.system",
            "dbus.session",
            "dbus.read:system:*:*",
            "dbus.read:system:org.a.B",
            "dbus.subscribe:system:*",
            "dbus.subscribe:user:org.a.B",
        ] {
            assert!(catalog.validate(invalid).is_err(), "{invalid}");
        }

        let read =
            parse_dbus_read_capability("dbus.read:system:org.a.Daemon:org.a.Daemon.Device").unwrap();
        let properties = DBUS_PROPERTIES_INTERFACE;
        assert!(read.permits(true, "org.a.Daemon", properties, "GetAll", Some("org.a.Daemon.Device")));
        assert!(read.permits(true, "org.a.Daemon", properties, "Get", Some("org.a.Daemon.Device")));
        assert!(read.permits(true, "org.a.Daemon", DBUS_INTROSPECTABLE_INTERFACE, "Introspect", None));
        assert!(!read.permits(true, "org.a.Daemon", properties, "Set", Some("org.a.Daemon.Device")));
        assert!(!read.permits(true, "org.a.Daemon", properties, "GetAll", Some("org.a.Other")));
        assert!(!read.permits(true, "org.a.Daemon", "org.a.Daemon.Device", "Reboot", None));
        assert!(!read.permits(false, "org.a.Daemon", properties, "GetAll", Some("org.a.Daemon.Device")));

        let subscribe = parse_dbus_subscribe_capability("dbus.subscribe:system:org.a.Daemon").unwrap();
        assert!(subscribe.permits(true, "org.a.Daemon"));
        assert!(!subscribe.permits(true, "org.b.Daemon"));
        assert!(!subscribe.permits(false, "org.a.Daemon"));
    }

    #[test]
    fn process_observe_requires_an_exact_basename() {
        let catalog = CapabilityCatalog::builtin();
        assert_eq!(
            catalog.validate("process.observe:wf-recorder"),
            Ok(PrivilegeLevel::Elevated)
        );
        for name in ["", ".", "..", "*", "x/y", "sh:*", "example file", "a?", &"x".repeat(256)] {
            assert!(catalog.validate(&format!("process.observe:{name}")).is_err());
        }
    }

    #[test]
    fn capabilities_describe_themselves_in_plain_language() {
        for (id, text) in [
            ("exec.command", "run any command"),
            ("exec.argv:wpctl:[\"status\"]", "run `wpctl status`"),
            ("exec.argv:curl:*", "run `curl` with any arguments"),
            ("exec.stdin:nmcli:[\"--ask\"]", "run `nmcli --ask` and send it input"),
            ("service.power.read", "read power status"),
            ("service.audio.control", "control audio"),
            ("service.notifications.post", "notifications: post"),
            ("fs.read:/proc/stat", "read files matching /proc/stat"),
            (
                "dbus.read:system:org.freedesktop.UPower:org.freedesktop.UPower.Device",
                "read org.freedesktop.UPower.Device properties from org.freedesktop.UPower (system bus)",
            ),
            (
                "dbus.subscribe:system:org.a.B",
                "watch org.a.B for changes (system bus)",
            ),
            (
                "dbus.call:session:*:org.a.Item",
                "call org.a.Item methods on any service (session bus)",
            ),
        ] {
            assert_eq!(describe_capability(id), text);
        }
    }

    #[test]
    fn fs_grants_match_path_patterns() {
        let catalog = CapabilityCatalog::builtin();
        assert_eq!(catalog.validate("fs.read:/proc/stat"), Ok(PrivilegeLevel::Standard));
        assert_eq!(
            catalog.validate("fs.watch:/sys/class/backlight/*/actual_brightness"),
            Ok(PrivilegeLevel::Standard)
        );
        assert_eq!(
            catalog.validate("fs.read:/**/applications/*.desktop"),
            Ok(PrivilegeLevel::Elevated)
        );
        assert_eq!(
            catalog.validate("fs.read:~/.config/app.json"),
            Ok(PrivilegeLevel::Elevated)
        );
        for invalid in [
            "fs.read",
            "fs.watch",
            "fs.read:proc/stat",
            "fs.read:/a/../b",
            "fs.read:/a/x**",
        ] {
            assert!(catalog.validate(invalid).is_err(), "{invalid}");
        }

        let (_, stat) = parse_fs_capability("fs.read:/proc/stat").unwrap();
        assert!(stat.matches("/proc/stat", None));
        assert!(stat.matches("//proc/./stat", None));
        assert!(!stat.matches("/proc/stat/../../etc/passwd", None));
        assert!(!stat.matches("/proc/meminfo", None));
        let (_, hwmon) = parse_fs_capability("fs.read:/sys/class/hwmon/hwmon*/name").unwrap();
        assert!(hwmon.matches("/sys/class/hwmon/hwmon3/name", None));
        assert!(!hwmon.matches("/sys/class/hwmon/hwmon3/temp1_input", None));
        let (_, desktop) = parse_fs_capability("fs.read:/**/applications/*.desktop").unwrap();
        assert!(desktop.matches("/usr/share/applications/firefox.desktop", None));
        assert!(desktop.matches("/applications/a.desktop", None));
        assert!(!desktop.matches("/usr/share/applications/firefox.png", None));
        let (_, home) = parse_fs_capability("fs.read:~/.config/*.json").unwrap();
        assert!(home.matches("/home/alice/.config/app.json", Some("/home/alice")));
        assert!(!home.matches("/home/bob/.config/app.json", Some("/home/alice")));
        assert!(!home.matches("/home/alice/.config/app.json", None));
    }

    fn words(alphabet: &[&str], max: usize) -> Vec<String> {
        let mut result = vec![String::new()];
        let mut level = vec![String::new()];
        for _ in 0..max {
            level = level
                .iter()
                .flat_map(|prefix| {
                    alphabet
                        .iter()
                        .map(move |suffix| format!("{prefix}{suffix}"))
                })
                .collect();
            result.extend(level.iter().cloned());
        }
        result
    }

    #[test]
    fn filesystem_globs_preserve_unicode_and_partition_semantics() {
        let texts = words(&["a", "é"], 4);
        for pattern in words(&["a", "é", "*"], 4) {
            for text in &texts {
                assert_eq!(
                    glob_segment(&pattern, text),
                    reference_glob_segment(&pattern, text),
                    "{pattern:?} {text:?}"
                );
            }
        }
        let patterns = words(&["a/", "é/", "**/", "a*/"], 4);
        let paths = words(&["a/", "é/"], 4);
        for pattern in &patterns {
            let pattern: Vec<_> = pattern.split_terminator('/').collect();
            for path in &paths {
                let path: Vec<_> = path.split_terminator('/').collect();
                assert_eq!(
                    glob_segments(&pattern, &path),
                    reference_glob_segments(&pattern, &path),
                    "{pattern:?} {path:?}"
                );
            }
        }
    }

    #[test]
    fn filesystem_glob_nonmatches_have_polynomial_work() {
        use std::cell::Cell;
        for size in [32, 128, 512] {
            let pattern = format!("*{}b", "a".repeat(size));
            let text = "a".repeat(size * 2);
            let comparisons = Cell::new(0usize);
            assert!(!wildcard_match(
                pattern.as_bytes(),
                text.as_bytes(),
                |c| *c == b'*',
                |a, b| {
                    comparisons.set(comparisons.get() + 1);
                    a == b
                }
            ));
            assert!(comparisons.get() <= pattern.len() * text.len());
            let pattern = format!("/{}b", "**/a/".repeat(size));
            let path = format!("/{}", vec!["a"; size * 2].join("/"));
            assert!(!PathPattern::parse(&pattern).unwrap().matches(&path, None));
        }
    }

    #[test]
    #[ignore = "release adversarial filesystem glob timing"]
    fn filesystem_glob_adversarial_profile() {
        use std::hint::black_box;
        use std::time::Instant;
        assert!(!cfg!(debug_assertions), "run with --release");
        for size in [8, 12, 16] {
            let pattern = format!("{}b", "*a".repeat(size));
            let text = "a".repeat(size);
            let segments: Vec<_> = (0..size).flat_map(|_| ["**", "a"]).chain(["b"]).collect();
            let path = vec!["a"; size];
            for (name, old) in [("iterative", false), ("recursive", true)] {
                let started = Instant::now();
                for _ in 0..100 {
                    assert!(!black_box(if old {
                        reference_glob_segment(black_box(&pattern), black_box(&text))
                    } else {
                        glob_segment(black_box(&pattern), black_box(&text))
                    }));
                }
                let single = started.elapsed();
                let started = Instant::now();
                for _ in 0..100 {
                    assert!(!black_box(if old {
                        reference_glob_segments(black_box(&segments), black_box(&path))
                    } else {
                        glob_segments(black_box(&segments), black_box(&path))
                    }));
                }
                eprintln!(
                    "glob {name} size={size} iterations=100 segment_us={:.3} path_us={:.3}",
                    single.as_secs_f64() * 1e6,
                    started.elapsed().as_secs_f64() * 1e6
                );
            }
        }
    }

    fn reference_glob_segments(pattern: &[&str], path: &[&str]) -> bool {
        match pattern.split_first() {
            None => path.is_empty(),
            Some((&"**", rest)) => {
                (0..=path.len()).any(|skip| reference_glob_segments(rest, &path[skip..]))
            }
            Some((segment, rest)) => path.split_first().is_some_and(|(first, tail)| {
                reference_glob_segment(segment, first)
                    && reference_glob_segments(rest, tail)
            }),
        }
    }

    fn reference_glob_segment(pattern: &str, text: &str) -> bool {
        match pattern.split_once('*') {
            None => pattern == text,
            Some((prefix, rest)) => {
                let Some(text) = text.strip_prefix(prefix) else {
                    return false;
                };
                (0..=text.len())
                    .filter(|index| text.is_char_boundary(*index))
                    .any(|index| reference_glob_segment(rest, &text[index..]))
            }
        }
    }

    #[test]
    fn dbus_own_grants_name_one_bus_name() {
        let catalog = CapabilityCatalog::builtin();
        assert_eq!(
            catalog.validate("dbus.own:session:org.freedesktop.Notifications"),
            Ok(PrivilegeLevel::Elevated)
        );
        assert_eq!(
            catalog.validate("dbus.own:system:org.mesh.Daemon"),
            Ok(PrivilegeLevel::High)
        );
        for invalid in [
            "dbus.own:session:*",
            "dbus.own:user:org.a.B",
            "dbus.own:session:org",
            "dbus.own:session::1.42",
        ] {
            assert!(catalog.validate(invalid).is_err(), "{invalid}");
        }
        assert_eq!(
            parse_dbus_own_capability("dbus.own:session:org.a.B"),
            Some(DbusOwnGrant {
                system: false,
                name: "org.a.B".into()
            })
        );
    }

    #[test]
    fn dbus_call_grants_scope_bus_destination_and_interface() {
        let catalog = CapabilityCatalog::builtin();
        assert_eq!(
            catalog.validate("dbus.call:session:*:org.kde.StatusNotifierItem"),
            Ok(PrivilegeLevel::Elevated)
        );
        assert_eq!(
            catalog.validate("dbus.call:system:org.freedesktop.UPower:org.freedesktop.UPower"),
            Ok(PrivilegeLevel::High)
        );
        for invalid in [
            "dbus.call:session:*",
            "dbus.call:user:*:org.a.B",
            "dbus.call:session:*:*",
            "dbus.call:session::1.42:org.a.B",
            "dbus.call:session:org:org.a.B",
            "dbus.call:session:org.a.B:org.a-b.C",
            "dbus.call:session:org.a.B:org.1a.C",
        ] {
            assert!(
                catalog.validate(invalid).is_err(),
                "{invalid} must be rejected"
            );
        }

        let any = parse_dbus_call_capability("dbus.call:session:*:org.a.Item").unwrap();
        assert!(any.permits(false, ":1.42", "org.a.Item"));
        assert!(!any.permits(true, ":1.42", "org.a.Item"));
        assert!(!any.permits(false, ":1.42", "org.a.Other"));
        let one =
            parse_dbus_call_capability("dbus.call:session:org.a.Watcher:org.a.Watcher").unwrap();
        assert!(one.permits(false, "org.a.Watcher", "org.a.Watcher"));
        assert!(!one.permits(false, "org.b.Watcher", "org.a.Watcher"));
    }

    #[derive(Clone, Copy, Debug, Default)]
    struct AllocationCounters {
        count: u64,
        allocated_bytes: u64,
        live_bytes: u64,
    }

    mod test_alloc {
        use super::AllocationCounters;
        use std::alloc::{GlobalAlloc, Layout, System};
        use std::cell::{Cell, RefCell};

        thread_local! {
            static TRACKING: Cell<bool> = const { Cell::new(false) };
            static COUNTERS: RefCell<AllocationCounters> =
                const { RefCell::new(AllocationCounters { count: 0, allocated_bytes: 0, live_bytes: 0 }) };
        }

        pub(super) fn begin() {
            TRACKING.with(|tracking| tracking.set(false));
            COUNTERS.with(|counters| counters.replace(AllocationCounters::default()));
            TRACKING.with(|tracking| tracking.set(true));
        }

        pub(super) fn end() -> AllocationCounters {
            TRACKING.with(|tracking| tracking.set(false));
            COUNTERS.with(|counters| *counters.borrow())
        }

        pub(super) fn reset_activity() {
            COUNTERS.with(|counters| {
                let mut counters = counters.borrow_mut();
                counters.count = 0;
                counters.allocated_bytes = 0;
            });
        }

        pub(super) fn snapshot() -> AllocationCounters {
            COUNTERS.with(|counters| *counters.borrow())
        }

        fn record(update: impl FnOnce(&mut AllocationCounters)) {
            TRACKING.with(|tracking| {
                if tracking.get() {
                    COUNTERS.with(|counters| update(&mut counters.borrow_mut()));
                }
            });
        }

        pub(super) struct CountingAllocator;

        unsafe impl GlobalAlloc for CountingAllocator {
            unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
                let pointer = unsafe { System.alloc(layout) };
                if !pointer.is_null() {
                    record(|counters| {
                        counters.count += 1;
                        counters.allocated_bytes += layout.size() as u64;
                        counters.live_bytes += layout.size() as u64;
                    });
                }
                pointer
            }

            unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
                let pointer = unsafe { System.alloc_zeroed(layout) };
                if !pointer.is_null() {
                    record(|counters| {
                        counters.count += 1;
                        counters.allocated_bytes += layout.size() as u64;
                        counters.live_bytes += layout.size() as u64;
                    });
                }
                pointer
            }

            unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
                unsafe { System.dealloc(pointer, layout) };
                record(|counters| {
                    counters.live_bytes = counters.live_bytes.saturating_sub(layout.size() as u64);
                });
            }

            unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
                let new_pointer = unsafe { System.realloc(pointer, layout, new_size) };
                if !new_pointer.is_null() {
                    record(|counters| {
                        counters.count += 1;
                        counters.allocated_bytes += new_size as u64;
                        counters.live_bytes = counters
                            .live_bytes
                            .saturating_sub(layout.size() as u64)
                            .saturating_add(new_size as u64);
                    });
                }
                new_pointer
            }
        }
    }

    #[global_allocator]
    static TEST_ALLOCATOR: test_alloc::CountingAllocator = test_alloc::CountingAllocator;

    #[test]
    fn interpreter_exec_grants_with_code_wildcards_are_unsafe() {
        let catalog = CapabilityCatalog::builtin();
        assert!(matches!(
            catalog.validate("exec.argv:sh:[\"-c\",\"test -S * && echo ok\"]"),
            Err(CapabilityPolicyError::UnsafeExecGrant { .. })
        ));
        assert!(matches!(
            catalog.validate("exec.argv:/usr/bin/python3.12:*"),
            Err(CapabilityPolicyError::UnsafeExecGrant { .. })
        ));
        assert_eq!(
            catalog.validate("exec.argv:sh:[\"-c\",\"test -S \\\"$1\\\"\",\"sh\",\"*\"]"),
            Ok(PrivilegeLevel::High)
        );
        assert_eq!(
            catalog.validate("exec.argv:hyprctl:[\"dispatch\",\"workspace\",\"*\"]"),
            Ok(PrivilegeLevel::High)
        );
    }

    #[test]
    fn exec_stdin_grants_name_their_arguments_and_never_reach_an_interpreter() {
        let catalog = CapabilityCatalog::builtin();
        assert_eq!(
            catalog.validate("exec.stdin:nmcli:[\"--ask\",\"device\",\"wifi\",\"connect\",\"*\"]"),
            Ok(PrivilegeLevel::High)
        );
        for interpreter in [
            "exec.stdin:sh:[]",
            "exec.stdin:sh:[\"-c\",\"cat\"]",
            "exec.stdin:/usr/bin/python3.12:[\"-\"]",
            "exec.stdin:env:[\"true\"]",
        ] {
            assert!(
                matches!(
                    catalog.validate(interpreter),
                    Err(CapabilityPolicyError::UnsafeExecGrant { .. })
                ),
                "{interpreter}"
            );
        }
        for malformed in ["exec.stdin:nmcli:*", "exec.stdin:nmcli", "exec.stdin"] {
            assert!(
                matches!(
                    catalog.validate(malformed),
                    Err(CapabilityPolicyError::UnknownCapability { .. })
                ),
                "{malformed}"
            );
        }
    }

    #[test]
    fn unknown_capabilities_fail_closed() {
        assert_eq!(
            CapabilityCatalog::builtin().validate("exec.wpctl"),
            Err(CapabilityPolicyError::UnknownCapability {
                module_id: String::new(),
                capability: "exec.wpctl".into(),
            })
        );
        assert_eq!(
            CapabilityCatalog::builtin().validate("exec.argv:wpctl:[\"get-volume\"]"),
            Ok(PrivilegeLevel::High)
        );
        assert_eq!(
            CapabilityCatalog::builtin().validate("service.unknown.read"),
            Err(CapabilityPolicyError::UnknownCapability {
                module_id: String::new(),
                capability: "service.unknown.read".into(),
            })
        );
    }

    #[test]
    fn required_capabilities_need_approval_and_optional_default_to_denied() {
        let policy =
            CapabilityPolicy::from_approvals([("@mesh/test".into(), vec!["theme.read".into()])]);
        let required = vec!["theme.read".into()];
        let optional = vec!["locale.read".into()];
        let effective = policy.resolve("@mesh/test", &required, &optional).unwrap();
        assert!(effective.granted_ids().any(|id| id == "theme.read"));
        assert!(!effective.granted_ids().any(|id| id == "locale.read"));
        assert_eq!(
            policy.resolve("@mesh/missing", &required, &[]),
            Err(CapabilityPolicyError::MissingRequiredApproval {
                module_id: "@mesh/missing".into(),
                capabilities: vec!["theme.read".into()],
            })
        );
    }

    #[test]
    fn optional_approval_is_included_in_effective_grants() {
        let policy = CapabilityPolicy::from_approvals([(
            "@mesh/test".into(),
            vec!["theme.read".into(), "locale.read".into()],
        )]);
        let effective = policy
            .resolve(
                "@mesh/test",
                &["theme.read".into()],
                &["locale.read".into()],
            )
            .unwrap();
        assert!(effective.granted_ids().any(|id| id == "locale.read"));
        assert_eq!(effective.into_capability_set().granted().len(), 2);
    }

    fn declaration(interface: &str, permission: &str, level: &str) -> ServicePermissionDeclaration {
        ServicePermissionDeclaration {
            interface: interface.into(),
            permission: permission.into(),
            level: level.into(),
        }
    }

    #[test]
    fn interface_declared_permissions_are_owned_classified_and_grantable() {
        let (catalog, errors) = CapabilityCatalog::builtin().with_service_permissions([
            declaration("mesh.weather", "service.weather.read", "standard"),
            declaration("mesh.weather", "service.weather.refresh", "elevated"),
            declaration("acme.sensors", "service.acme.sensors.calibrate", "high"),
        ]);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            catalog.validate("service.weather.read"),
            Ok(PrivilegeLevel::Standard)
        );
        assert_eq!(
            catalog.validate("service.weather.refresh"),
            Ok(PrivilegeLevel::Elevated)
        );
        assert_eq!(
            catalog.validate("service.acme.sensors.calibrate"),
            Ok(PrivilegeLevel::High)
        );
        assert!(
            CapabilityCatalog::builtin()
                .validate("service.weather.read")
                .is_err()
        );

        let policy = CapabilityPolicy::from_approvals([(
            "@me/forecast".to_string(),
            vec!["service.weather.read".to_string()],
        )]);
        let granted = policy
            .resolve_in(
                &catalog,
                "@me/forecast",
                &["service.weather.read".into()],
                &[],
            )
            .expect("a declared permission resolves");
        assert!(granted.granted_ids().any(|id| id == "service.weather.read"));
        assert!(
            policy
                .resolve("@me/forecast", &["service.weather.read".into()], &[])
                .is_err(),
            "the closed builtin catalog still rejects it"
        );
    }

    #[test]
    fn interface_permissions_cannot_escape_their_namespace_or_shadow_others() {
        let (catalog, errors) = CapabilityCatalog::builtin().with_service_permissions([
            declaration("mesh.weather", "service.audio.read", "standard"),
            declaration("mesh.weather", "net.http", "standard"),
            declaration("mesh.weather", "service.weather.", "standard"),
            declaration("mesh.weather", "service.weather.Read", "standard"),
            declaration("mesh.weather", "service.weather.read", "root"),
            declaration("mesh.audio", "service.audio.control", "standard"),
            declaration("mesh.weather", "service.weather.read", "standard"),
            declaration("mesh.weather", "service.weather.read", "standard"),
        ]);
        let reasons = errors
            .iter()
            .map(|error| (error.permission.as_str(), error.reason.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(reasons.len(), 6, "{reasons:#?}");
        assert!(reasons[0].1.contains("service.weather.<operation>"));
        assert!(reasons[1].1.contains("service.weather.<operation>"));
        assert!(reasons[4].1.contains("privilege level 'root'"));
        assert!(reasons[5].1.contains("built-in"));
        // Redeclaring one's own permission is idempotent.
        assert_eq!(
            catalog.validate("service.weather.read"),
            Ok(PrivilegeLevel::Standard)
        );
        assert!(
            catalog.validate("net.http").is_ok(),
            "host powers are untouched"
        );
        assert_eq!(
            catalog.service_permissions()["service.weather.read"].owner,
            "mesh.weather"
        );
    }

    #[test]
    fn a_second_interface_cannot_claim_an_owned_permission() {
        let (catalog, errors) = CapabilityCatalog::builtin().with_service_permissions([
            declaration("acme.sensors", "service.acme.sensors.read", "standard"),
            declaration("acme", "service.acme.sensors.read", "high"),
        ]);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].reason.contains("already owned by acme.sensors"));
        assert_eq!(
            catalog.validate("service.acme.sensors.read"),
            Ok(PrivilegeLevel::Standard)
        );
    }

    #[test]
    fn catalog_capability_set_rejects_unknown_ids() {
        let catalog = CapabilityCatalog::builtin();
        assert!(
            catalog
                .capability_set(["service.audio.control"])
                .unwrap()
                .is_granted(&Capability::new("service.audio.control"))
        );
        assert!(matches!(
            catalog.capability_set(["service.unknown.control"]),
            Err(CapabilityPolicyError::UnknownCapability {
                module_id,
                capability
            }) if module_id.is_empty() && capability == "service.unknown.control"
        ));
    }

    #[test]
    fn shipped_debug_capabilities_have_explicit_catalog_privileges() {
        let catalog = CapabilityCatalog::builtin();
        assert_eq!(
            catalog.validate("service.debug.read"),
            Ok(PrivilegeLevel::Elevated)
        );
        assert_eq!(
            catalog.validate("service.debug.control"),
            Ok(PrivilegeLevel::Elevated)
        );

        let policy = CapabilityPolicy::from_approvals([(
            "@mesh/debug-inspector".into(),
            vec![
                "locale.read".into(),
                "service.debug.control".into(),
                "service.debug.read".into(),
                "shell.surface".into(),
            ],
        )]);
        let effective = policy
            .resolve(
                "@mesh/debug-inspector",
                &[
                    "shell.surface".into(),
                    "service.debug.read".into(),
                    "service.debug.control".into(),
                    "locale.read".into(),
                ],
                &[],
            )
            .expect("the shipped debug inspector approval should resolve");
        assert_eq!(
            effective.granted_ids().collect::<Vec<_>>(),
            vec![
                "locale.read",
                "service.debug.control",
                "service.debug.read",
                "shell.surface"
            ]
        );
    }

    // cargo test -p mesh-core-capability --release -- capability_activation_release_benchmark --ignored --nocapture
    #[test]
    #[ignore = "paired retained allocation counts for script callbacks"]
    fn capability_proof_clone_profile() {
        let grants = CapabilitySet::from_ids([
            "shell.surface",
            "shell.widget",
            "theme.read",
            "locale.read",
            "service.audio.read",
            "service.audio.control",
            "service.time.read",
            "service.brightness.read",
            "service.bluetooth.read",
            "service.device.read",
        ]);
        for run in 0..5 {
            for shared in [run % 2 == 0, run % 2 != 0] {
                test_alloc::begin();
                let mut retained = Vec::new();
                let mut copied = Vec::new();
                for _ in 0..100 {
                    if shared {
                        let owner =
                            CapabilitySet::from_ids(grants.granted().iter().map(Capability::id));
                        retained.extend((0..6).map(|_| owner.clone()));
                    } else {
                        let owner = grants.granted().clone();
                        copied.extend((0..6).map(|_| owner.clone()));
                    }
                }
                let stats = test_alloc::end();
                assert_eq!(copied.len() + retained.len(), 600);
                if shared {
                    assert!(stats.live_bytes < 150_000, "{stats:?}");
                } else {
                    assert!(stats.live_bytes > 300_000, "{stats:?}");
                }
                eprintln!("capability_proof_clone_profile run={run} shared={shared} {stats:?}");
            }
        }
    }

    #[test]
    #[ignore = "release-only capability activation allocation benchmark"]
    fn capability_activation_release_benchmark() {
        const MODULE_COUNT: usize = 500;
        const GRANTS_PER_MODULE: usize = 10;
        const ROOT_COUNT: usize = 4;
        const RESTART_COUNT: usize = 50;
        const WARMUP_COUNT: usize = 3;
        const REQUIRED_GRANTS: usize = 5;
        const GRANTS: [&str; GRANTS_PER_MODULE] = [
            "shell.surface",
            "shell.widget",
            "theme.read",
            "locale.read",
            "service.audio.read",
            "service.brightness.read",
            "service.bluetooth.read",
            "service.composition.read",
            "service.debug.read",
            "service.device.read",
        ];

        let mut samples = Vec::with_capacity(RESTART_COUNT);
        let mut allocations = Vec::with_capacity(RESTART_COUNT);
        test_alloc::begin();
        let fixture = capability_activation_benchmark_fixture(
            MODULE_COUNT,
            &GRANTS,
            REQUIRED_GRANTS,
            ROOT_COUNT,
        );
        let fixture_live_bytes = test_alloc::snapshot().live_bytes;
        let mut last_activation = None;

        for _ in 0..WARMUP_COUNT {
            drop(last_activation.take());
            last_activation = Some(activate_capabilities(&fixture));
        }
        drop(last_activation.take());
        test_alloc::reset_activity();

        for _ in 0..RESTART_COUNT {
            drop(last_activation.take());
            test_alloc::reset_activity();
            let started = std::time::Instant::now();
            let activation = activate_capabilities(&fixture);
            let elapsed = started.elapsed().as_nanos();
            last_activation = Some(activation);
            let counters = test_alloc::snapshot();
            samples.push(elapsed);
            allocations.push(counters);
        }

        let final_counters = test_alloc::end();
        samples.sort_unstable();

        let min_ns = samples[0];
        let median_ns = samples[samples.len() / 2];
        let p95_ns = samples[(samples.len() * 95) / 100];
        let max_ns = *samples.last().expect("benchmark has samples");
        let min_allocations = allocations.iter().map(|item| item.count).min().unwrap();
        let max_allocations = allocations.iter().map(|item| item.count).max().unwrap();
        let min_allocated_bytes = allocations
            .iter()
            .map(|item| item.allocated_bytes)
            .min()
            .unwrap();
        let max_allocated_bytes = allocations
            .iter()
            .map(|item| item.allocated_bytes)
            .max()
            .unwrap();
        let min_retained_bytes = allocations
            .iter()
            .map(|item| item.live_bytes.saturating_sub(fixture_live_bytes))
            .min()
            .unwrap();
        let max_retained_bytes = allocations
            .iter()
            .map(|item| item.live_bytes.saturating_sub(fixture_live_bytes))
            .max()
            .unwrap();
        let activation = last_activation
            .as_ref()
            .expect("benchmark should retain its final activation");

        assert_eq!(activation.effective.len(), MODULE_COUNT);
        assert_eq!(
            activation
                .effective
                .values()
                .map(|effective| effective.granted_ids().count())
                .sum::<usize>(),
            MODULE_COUNT * GRANTS_PER_MODULE
        );
        assert_eq!(activation.roots.len(), ROOT_COUNT);
        assert!(
            activation
                .roots
                .iter()
                .all(|capabilities| capabilities.granted().len() == GRANTS_PER_MODULE)
        );

        eprintln!(
            "MESH_PERF metric=capability_activation modules={MODULE_COUNT} grants_per_module={GRANTS_PER_MODULE} roots={ROOT_COUNT} restarts={RESTART_COUNT} warmups={WARMUP_COUNT} latency_ns={min_ns}..{max_ns} median_ns={median_ns} p95_ns={p95_ns} allocations={min_allocations}..{max_allocations} allocated_bytes={min_allocated_bytes}..{max_allocated_bytes} retained_bytes={min_retained_bytes}..{max_retained_bytes} fixture_retained_bytes={} final_retained_bytes={}",
            fixture_live_bytes,
            final_counters.live_bytes.saturating_sub(fixture_live_bytes)
        );
    }

    struct CapabilityBenchmarkModule {
        id: String,
        required: Vec<String>,
        optional: Vec<String>,
    }

    struct CapabilityBenchmarkFixture {
        policy: CapabilityPolicy,
        modules: Vec<CapabilityBenchmarkModule>,
        root_modules: Vec<usize>,
    }

    struct CapabilityActivation {
        effective: std::collections::HashMap<String, EffectiveCapabilities>,
        roots: Vec<CapabilitySet>,
    }

    fn capability_activation_benchmark_fixture(
        module_count: usize,
        grants: &[&str],
        required_count: usize,
        root_count: usize,
    ) -> CapabilityBenchmarkFixture {
        let modules = (0..module_count)
            .map(|index| CapabilityBenchmarkModule {
                id: format!("@mesh/benchmark-{index:03}"),
                required: grants[..required_count]
                    .iter()
                    .map(|grant| (*grant).to_string())
                    .collect(),
                optional: grants[required_count..]
                    .iter()
                    .map(|grant| (*grant).to_string())
                    .collect(),
            })
            .collect::<Vec<_>>();
        let approvals = modules
            .iter()
            .map(|module| {
                (
                    module.id.clone(),
                    grants.iter().map(|grant| (*grant).to_string()).collect(),
                )
            })
            .collect::<Vec<_>>();

        CapabilityBenchmarkFixture {
            policy: CapabilityPolicy::from_approvals(approvals),
            modules,
            root_modules: (0..root_count).collect(),
        }
    }

    fn activate_capabilities(fixture: &CapabilityBenchmarkFixture) -> CapabilityActivation {
        let mut effective = std::collections::HashMap::with_capacity(fixture.modules.len());
        for module in &fixture.modules {
            let resolved = fixture
                .policy
                .resolve(&module.id, &module.required, &module.optional)
                .expect("benchmark declarations should be approved");
            effective.insert(module.id.clone(), resolved);
        }

        let roots = fixture
            .root_modules
            .iter()
            .map(|&module_index| effective[&fixture.modules[module_index].id].into_capability_set())
            .collect();
        CapabilityActivation { effective, roots }
    }
}
