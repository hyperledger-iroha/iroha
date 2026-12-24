/// Longest artifact or bundle path a service revision may declare.
///
/// Every hosting node applies this bound again when it plans artifact hydration, so a path the
/// chain admits is a path each host can process.
pub const SORA_ARTIFACT_PATH_MAX_BYTES_V1: usize = 4 * 1024;
/// Longest route prefix, handler route or health-check path a service revision may declare.
///
/// Hosts repeat the health-check path inside probe errors that they persist with a 4096-byte
/// bound, so one path stays well below that bound.
pub const SORA_HTTP_PATH_MAX_BYTES_V1: usize = 512;
/// Path at which Torii mounts the public Soracloud gateway.
pub const SORA_PUBLIC_ROUTE_MOUNT_PATH_V1: &str = "/api";
/// Longest service material name or config-export file target.
pub const SORA_SERVICE_MATERIAL_NAME_MAX_BYTES_V1: usize = 256;
/// Most `/`-separated segments in a service material name or config-export file target.
///
/// A host stores each segment as one path component of up to about 100 bytes. Four segments
/// below a service revision directory stay inside the shortest supported host path limit.
pub const SORA_SERVICE_MATERIAL_NAME_MAX_SEGMENTS_V1: usize = 4;
/// Longest segment of a service material name or config-export file target.
///
/// A host writes each export through a temporary sibling file whose name adds a prefix, process
/// ID, sequence and suffix. This bound leaves room for them in one file name.
pub const SORA_SERVICE_MATERIAL_NAME_SEGMENT_MAX_BYTES_V1: usize = 128;

/// Check one service config name, secret name or config-export file target.
///
/// This is the only spelling rule for these names. Admission, mutations, snapshot restore, Torii
/// and the hosts use it, so every admitted name maps to one file below its root directory.
///
/// # Errors
/// Returns the violated constraint, phrased to follow the field name.
pub fn check_sora_service_material_name_v1(value: &str) -> Result<(), &'static str> {
    if value.trim().is_empty() {
        return Err("must not be empty");
    }
    if value.trim().len() != value.len() {
        return Err("must not include leading or trailing whitespace");
    }
    if value.len() > SORA_SERVICE_MATERIAL_NAME_MAX_BYTES_V1 {
        return Err("must not exceed 256 bytes");
    }
    if value.chars().any(char::is_control) {
        return Err("must not contain control characters");
    }
    let mut segments = 0_usize;
    for segment in value.split('/') {
        segments += 1;
        if segments > SORA_SERVICE_MATERIAL_NAME_MAX_SEGMENTS_V1 {
            return Err("must not contain more than 4 `/`-separated segments");
        }
        if matches!(segment, "" | "." | "..") {
            return Err("must not contain empty, `.` or `..` segments");
        }
        if segment.len() > SORA_SERVICE_MATERIAL_NAME_SEGMENT_MAX_BYTES_V1 {
            return Err("must not contain a segment longer than 128 bytes");
        }
    }
    Ok(())
}
/// Find a name that is also a directory of another name in the same set.
///
/// A host stores a name as a file, and the parent segments of a name as directories. A set with
/// both `ui` and `ui/theme` therefore has no valid layout. Returns the shorter name first.
pub fn find_sora_service_material_conflict_v1<'a>(
    names: impl IntoIterator<Item = &'a str>,
) -> Option<(&'a str, &'a str)> {
    let names: BTreeSet<&'a str> = names.into_iter().collect();
    names.iter().find_map(|name| {
        name.match_indices('/')
            .map(|(separator, _)| &name[..separator])
            .find(|parent| names.contains(parent))
            .map(|parent| (parent, *name))
    })
}
fn validate_service_material_name(
    manifest: &'static str,
    field: &'static str,
    value: &str,
) -> Result<(), SoracloudManifestError> {
    validate_nonblank_field(manifest, field, value)?;
    check_sora_service_material_name_v1(value)
        .map_err(|reason| invalid_field(manifest, field, reason))
}
fn validate_service_material_layout<'a>(
    manifest: &'static str,
    field: &'static str,
    names: impl IntoIterator<Item = &'a str>,
) -> Result<(), SoracloudManifestError> {
    find_sora_service_material_conflict_v1(names).map_or(Ok(()), |(parent, name)| {
        Err(invalid_field(
            manifest,
            field,
            format!("`{parent}` cannot be both a stored name and a parent of `{name}`"),
        ))
    })
}
/// Check one config-export file target, relative to the export directory.
///
/// A target follows [`check_sora_service_material_name_v1`]. Because a host keeps its spelling, it
/// may also only use characters that every supported file system stores unchanged.
///
/// # Errors
/// Returns the violated constraint, phrased to follow the field name.
pub fn check_sora_config_export_file_path_v1(value: &str) -> Result<(), &'static str> {
    check_sora_service_material_name_v1(value)?;
    if value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'/'))
    {
        Ok(())
    } else {
        Err("must use only ASCII letters, digits, '.', '_' or '-' in every segment")
    }
}
fn validate_config_export_relative_path(value: &str) -> Result<(), SoracloudManifestError> {
    let manifest = "sora container manifest";
    let field = "config_exports";
    validate_nonblank_field(manifest, field, value)?;
    check_sora_config_export_file_path_v1(value).map_err(|reason| {
        invalid_field(
            manifest,
            field,
            format!("config export file path `{value}` {reason}"),
        )
    })
}
fn validate_artifact_path(
    manifest: &'static str,
    field: &'static str,
    value: &str,
) -> Result<(), SoracloudManifestError> {
    validate_nonblank_field(manifest, field, value)?;
    if value.len() > SORA_ARTIFACT_PATH_MAX_BYTES_V1 {
        return Err(invalid_field(
            manifest,
            field,
            format!("must not exceed {SORA_ARTIFACT_PATH_MAX_BYTES_V1} bytes"),
        ));
    }
    Ok(())
}
/// Accept only a path that reaches its target unchanged through URL parsing and Torii's strict
/// request-target checks.
fn validate_http_path(
    manifest: &'static str,
    field: &'static str,
    value: &str,
) -> Result<(), SoracloudManifestError> {
    validate_absolute_path(manifest, field, value)?;
    if value.len() > SORA_HTTP_PATH_MAX_BYTES_V1 {
        return Err(invalid_field(
            manifest,
            field,
            format!("must not exceed {SORA_HTTP_PATH_MAX_BYTES_V1} bytes"),
        ));
    }
    if !value.bytes().all(|byte| {
        byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'/' | b'-'
                    | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
            )
    }) {
        return Err(invalid_field(
            manifest,
            field,
            "must use only unescaped ASCII URL path characters",
        ));
    }
    Ok(())
}
/// Accept only a host and prefix that the public gateway can match.
fn validate_route_target(route: &SoraRouteTargetV1) -> Result<(), SoracloudManifestError> {
    let manifest = "sora service manifest";
    validate_nonblank_field(manifest, "route.host", &route.host)?;
    validate_http_path(manifest, "route.path_prefix", &route.path_prefix)?;
    if route.visibility != SoraRouteVisibilityV1::Public {
        return Ok(());
    }
    validate_public_host(manifest, "route.host", &route.host)?;
    let below_mount = route
        .path_prefix
        .strip_prefix(SORA_PUBLIC_ROUTE_MOUNT_PATH_V1)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
    if !below_mount {
        return Err(invalid_field(
            manifest,
            "route.path_prefix",
            format!(
                "public routes must be `{SORA_PUBLIC_ROUTE_MOUNT_PATH_V1}` or below it, where Torii mounts the gateway"
            ),
        ));
    }
    Ok(())
}
