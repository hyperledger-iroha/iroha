//! Offline review of the public Taira account-controller transition.
//! Only an unsigned draft may leave this program. It does not load an operator key.
#[cfg(feature = "native-successor")]
#[path = "taira-review-runtime/plan.rs"]
mod plan;

#[cfg(not(feature = "native-successor"))]
fn main() -> std::process::ExitCode {
    eprintln!("taira-review-runtime requires the native-successor feature");
    std::process::ExitCode::FAILURE
}

#[cfg(feature = "native-successor")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use iroha_fs::PrivateDirectory;
    use std::path::Path;
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let [source, height, destination, options @ ..] = args.as_slice() else {
        return Err(
            "usage: taira-review-runtime INVENTORY_DIR PROSPECTIVE_HEIGHT NEW_DIR [DONOR_DIR [--full-catalog]]"
                .into(),
        );
    };
    let complete = match options {
        [] | [_] => false,
        [_, flag] if flag == "--full-catalog" => true,
        _ => return Err("unexpected arguments".into()),
    };
    let input = PrivateDirectory::open(Path::new(source))?;
    let raw = input.read("runtime-review.json", 1 << 20)?;
    let height = height.parse::<u64>()?;
    let (draft, change) = if let Some(donor) = options.first() {
        let dir = PrivateDirectory::open(Path::new(donor))?;
        let selection = dir.read("runtime-selection.json", 4 << 20)?;
        let definitions = dir.read("runtime-definitions.json", 64 << 20)?;
        let (draft, published, change) = plan::Draft::project(
            std::str::from_utf8(&selection)?,
            std::str::from_utf8(&definitions)?,
            height,
        )
        .map_err(|code| format!("donor projection refused ({code})"))?;
        draft.check_inventory(&raw)?;
        dir.revalidate()?;
        (draft, Some((change, published)))
    } else {
        (plan::Draft::prepare(&raw, height)?, None)
    };
    input.revalidate()?;
    let mut output = vec![
        (
            "proposed-selection.norito",
            norito::encode_canonical(&draft.selection)?,
        ),
        (
            "proposed-publications.norito",
            norito::encode_canonical(&draft.additions)?,
        ),
    ];
    if let Some((change, published)) = change {
        output.push((
            "unqualified-change-set.norito",
            norito::encode_canonical(&change)?,
        ));
        if complete {
            // Preserve inactive definitions, too. These are inputs for
            // independent release review, without an image or approval.
            output.push((
                "proposed-definitions.norito",
                norito::encode_canonical(&published)?,
            ));
        }
    }
    let destination = Path::new(destination);
    let parent = PrivateDirectory::open(destination.parent().ok_or("no private parent")?)?;
    let files = output
        .iter()
        .map(|(n, v)| (*n, v.as_slice()))
        .collect::<Vec<_>>();
    let child = parent.publish_private_child(
        destination.file_name().ok_or("missing destination")?,
        &files,
    )?;
    let opened = PrivateDirectory::open(destination)?;
    if child.identity()? != opened.identity()?
        || opened.entries(files.len() + 1)?.len() != files.len()
    {
        return Err("draft publication changed".into());
    }
    for (name, body) in files {
        if opened.read(name, body.len())?.as_slice() != body {
            return Err("draft readback differs".into());
        }
    }
    opened.revalidate()?;
    parent.revalidate()?;
    println!(
        "height={height} selection={} bindings={} installed={} active={} publications={} services_changed={} extra_wire_disabled=true donor_replayed={} authorized=false",
        draft.selection.id()?,
        draft.selection.bindings.len(),
        draft.selection.installed_storage.len(),
        draft.selection.active.len(),
        draft.additions.len(),
        draft.services_changed,
        !options.is_empty()
    );
    Ok(())
}
