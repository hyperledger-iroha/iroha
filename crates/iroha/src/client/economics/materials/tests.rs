//! Public hearing files are read locally against one fresh signed observation.

use std::fs;

use super::super::tests::{pending_docket, response};
use super::*;
use crate::client::{
    evidence_http_tests::{base_url, capture_request, client_with_base_url},
    tests::assert_canonical_account_signed_request,
};
use iroha_data_model::governance::economics::{
    civic::{MAX_MATERIALS, PublicationV1},
    frame,
};

const FACILITY: Id = [11; 32];
const CASE: Id = [12; 32];
const RECORD: Id = [56; 32];

fn document(path: &Path, kind: Kind, bytes: &[u8]) -> PublicationV1 {
    let content = Client::economic_document_digest(bytes).unwrap();
    fs::write(path.join(hex::encode(content)), bytes).unwrap();
    PublicationV1 { kind, content }
}

fn hearing(client: &Client, path: &Path) -> PetitionReadV1 {
    let mut view = pending_docket(client.network_id, FACILITY, CASE);
    let docket = view.docket.as_mut().unwrap();
    docket.status.phase = Phase::Hearing;
    docket.status.hearing_by = Some(52);
    docket.status.record = RECORD;
    docket.status.unanswered = 1;
    let proposal = document(path, Kind::Proposal, b"An original proposal\r\n");
    let objection = document(path, Kind::Question, b"How long?");
    docket.materials = vec![
        proposal,
        document(path, Kind::Competing, b"Second proposal"),
        document(path, Kind::NoAction, b"Maintain the status quo"),
        document(path, Kind::Investigation, b"Public report\0\xff"),
        document(path, Kind::Translation(proposal.content), "提案".as_bytes()),
        objection,
        document(path, Kind::Response(objection.content), b"Ten days"),
        document(path, Kind::Question, b"Who pays?"),
        document(path, Kind::Dissent, b"Dissent"),
    ];
    view
}

fn verify(
    client: &Client,
    view: &PetitionReadV1,
    record: Id,
    reviewed: Id,
    path: &Path,
) -> Result<PetitionReadV1> {
    let (result, request) = capture_request(response(frame(view).unwrap()), |transport| {
        client
            .clone()
            .with_test_http_transport(transport)
            .verify_economic_materials(FACILITY, CASE, record, reviewed, path)
    });
    assert_canonical_account_signed_request(client, &request);
    assert_eq!(
        request.url.path(),
        format!(
            "/v1/gov/economics/facilities/{}/petitions/{}",
            hex::encode(FACILITY),
            hex::encode(CASE)
        )
    );
    assert!(request.url.query().is_none() && request.body.is_empty());
    assert_eq!(request.max_response_bytes, MAX_OPERATION_BYTES);
    result
}

#[test]
fn economic_materials_verify_exact_public_bytes_before_and_after_attestation() -> Result<()> {
    let client = client_with_base_url(base_url());
    let temp = tempfile::tempdir()?;
    let path = temp.path().canonicalize()?;
    let mut view = hearing(&client, &path);
    let reviewed = Client::economic_materials_digest(&view)?;
    let docket = view.docket.as_ref().unwrap();
    assert_eq!(
        docket.materials[0].content,
        *iroha_crypto::Hash::new(b"An original proposal\r\n").as_ref()
    );
    let expected = frame(&(
        b"iroha.governance.economics.materials.v1".to_vec(),
        view.network,
        FACILITY,
        CASE,
        RECORD,
        docket.materials.clone(),
    ))
    .unwrap();
    assert_eq!(reviewed, *iroha_crypto::Hash::new(expected).as_ref());
    // No file for the initial filing, eligibility evidence or authors.
    assert!(!path.join(hex::encode(docket.evidence)).exists());
    assert_eq!(verify(&client, &view, RECORD, reviewed, &path)?, view);
    view.height += 1;
    view.docket.as_mut().unwrap().attested_root = Some(RECORD);
    view.docket.as_mut().unwrap().status.phase = Phase::Closed;
    assert_eq!(verify(&client, &view, RECORD, reviewed, &path)?, view);
    let file = path.join(hex::encode(
        view.docket.as_ref().unwrap().materials[0].content,
    ));
    for bytes in [
        b"An original proposal\n".to_vec(),
        Vec::new(),
        vec![1; MAX_OPERATION_BYTES + 1],
    ] {
        fs::write(&file, &bytes)?;
        let failure = verify(&client, &view, RECORD, reviewed, &path).unwrap_err();
        let message = format!("{failure:?}");
        assert!(!message.contains("original proposal"));
        assert!(!message.contains(path.to_str().unwrap()));
    }
    fs::remove_file(&file)?;
    assert!(verify(&client, &view, RECORD, reviewed, &path).is_err());
    fs::create_dir(&file)?;
    assert!(verify(&client, &view, RECORD, reviewed, &path).is_err());
    Ok(())
}

#[test]
fn economic_materials_refuse_stale_roots_foreign_subjects_and_relabelled_documents() -> Result<()> {
    let client = client_with_base_url(base_url());
    let temp = tempfile::tempdir()?;
    let path = temp.path().canonicalize()?;
    let view = hearing(&client, &path);
    let reviewed = Client::economic_materials_digest(&view)?;
    assert!(verify(&client, &view, [8; 32], reviewed, &path).is_err());
    assert!(verify(&client, &view, RECORD, [9; 32], &path).is_err());
    let mut foreign = view.clone();
    foreign.network = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"other network")),
    );
    assert!(
        verify(
            &client,
            &foreign,
            RECORD,
            Client::economic_materials_digest(&foreign)?,
            &path
        )
        .is_err()
    );
    let mut wrong = view.clone();
    wrong.facility = [13; 32];
    assert!(
        verify(
            &client,
            &wrong,
            RECORD,
            Client::economic_materials_digest(&wrong)?,
            &path
        )
        .is_err()
    );
    let mut wrong = view.clone();
    wrong.case = [14; 32];
    wrong.docket.as_mut().unwrap().status.case = wrong.case;
    assert!(
        verify(
            &client,
            &wrong,
            RECORD,
            Client::economic_materials_digest(&wrong)?,
            &path
        )
        .is_err()
    );
    let mut stale = view.clone();
    stale.docket.as_mut().unwrap().status.record = [15; 32];
    assert!(verify(&client, &stale, RECORD, reviewed, &path).is_err());
    let mut absent = view.clone();
    absent.docket = None;
    assert!(verify(&client, &absent, RECORD, reviewed, &path).is_err());

    // Both variants have the same files and pass structural checks.
    // They still differ from the list and relationships a reader reviewed.
    let mut changed = view.clone();
    changed.docket.as_mut().unwrap().materials.swap(0, 1);
    assert_ne!(Client::economic_materials_digest(&changed)?, reviewed);
    assert!(verify(&client, &changed, RECORD, reviewed, &path).is_err());
    let mut changed = view.clone();
    let items = &mut changed.docket.as_mut().unwrap().materials;
    items[4].kind = Kind::Translation(items[1].content);
    assert_ne!(Client::economic_materials_digest(&changed)?, reviewed);
    assert!(verify(&client, &changed, RECORD, reviewed, &path).is_err());
    items_invalid(&view);
    let mut incomplete = view.clone();
    incomplete.docket.as_mut().unwrap().materials.remove(3);
    let partial = Client::economic_materials_digest(&incomplete)?;
    assert!(verify(&client, &incomplete, RECORD, partial, &path).is_err());
    Ok(())
}

fn items_invalid(view: &PetitionReadV1) {
    let docs = &view.docket.as_ref().unwrap().materials;
    for (index, kind) in [
        (4, Kind::Translation(docs[5].content)),
        (6, Kind::Response(docs[0].content)),
        (6, Kind::Dissent),
    ] {
        let mut bad = view.clone();
        bad.docket.as_mut().unwrap().materials[index].kind = kind;
        assert!(Client::economic_materials_digest(&bad).is_err());
    }
    let mut bad = view.clone();
    bad.docket.as_mut().unwrap().materials[8].content = docs[0].content;
    assert!(Client::economic_materials_digest(&bad).is_err());
}

#[test]
fn economic_materials_bound_individual_sizes_and_the_complete_archive() -> Result<()> {
    assert!(Client::economic_document_digest(&[]).is_err());
    assert!(Client::economic_document_digest(&vec![0; MAX_OPERATION_BYTES + 1]).is_err());
    let client = client_with_base_url(base_url());
    let temp = tempfile::tempdir()?;
    let path = temp.path().canonicalize()?;
    let mut view = hearing(&client, &path);
    let items = &mut view.docket.as_mut().unwrap().materials;
    let used = items.iter().try_fold(0u64, |n, p| {
        fs::metadata(path.join(hex::encode(p.content))).map(|meta| n + meta.len())
    })?;
    let mut remaining = usize::try_from(MAX_ARCHIVE_BYTES - used)?;
    while remaining != 0 {
        let n = remaining.min(MAX_OPERATION_BYTES);
        items.push(document(
            &path,
            Kind::Dissent,
            &vec![u8::try_from(items.len())?; n],
        ));
        remaining -= n;
    }
    let reviewed = Client::economic_materials_digest(&view)?;
    verify(&client, &view, RECORD, reviewed, &path)?;
    view.docket
        .as_mut()
        .unwrap()
        .materials
        .push(document(&path, Kind::Dissent, &[255]));
    let over = Client::economic_materials_digest(&view)?;
    assert!(verify(&client, &view, RECORD, over, &path).is_err());
    let docket = view.docket.as_mut().unwrap();
    docket.materials.remove(3);
    while docket.materials.len() < MAX_MATERIALS {
        let id = u8::try_from(docket.materials.len())?;
        docket.materials.push(PublicationV1 {
            kind: Kind::Dissent,
            content: [id; 32],
        });
    }
    // The last slot must remain available for the missing investigation.
    assert!(Client::economic_materials_digest(&view).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn economic_materials_refuse_linked_directories_and_linked_public_files() -> Result<()> {
    use std::os::unix::fs::symlink;

    let client = client_with_base_url(base_url());
    let temp = tempfile::tempdir()?;
    let path = temp.path().canonicalize()?;
    let archive = path.join("public");
    fs::create_dir(&archive)?;
    let view = hearing(&client, &archive);
    let reviewed = Client::economic_materials_digest(&view)?;
    let link = path.join("linked");
    symlink(&archive, &link)?;
    assert!(verify(&client, &view, RECORD, reviewed, &link).is_err());
    let content = view.docket.as_ref().unwrap().materials[0].content;
    let file = archive.join(hex::encode(content));
    let outside = path.join("other");
    fs::rename(&file, &outside)?;
    symlink(&outside, &file)?;
    assert!(verify(&client, &view, RECORD, reviewed, &archive).is_err());
    Ok(())
}
