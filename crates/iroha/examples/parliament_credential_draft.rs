//! Prepare a public seat registration for the existing account-authenticated Parliament draft route.
//!
//! Run `parliament_credential_draft NETWORK_ID ACCOUNT_I105 BODY.nrt ASSIGNMENT_HEX WALLET_DIR` with the
//! authenticated body-context frame and seat assignment of the named account. The private wallet directory retains the reusable credential secret
//! and the exact registration across interruption and retry. Standard output is the public JSON
//! instruction accepted by `/v1/gov/anonymous-parliament/credentials/draft`. The wallet owner
//! confirms the draft and uses their ordinary account signing workflow.

use std::{fs::File, io::Read as _, path::Path};

use eyre::{OptionExt, Result, bail, ensure};
use iroha::data_model::{
    NetworkId,
    account::AccountId,
    governance::{
        anonymous_ballot::{BALLOT_CONTEXT_MAX_BYTES_V1, BallotBodyContextV1},
        types::AssignmentId,
    },
};
use iroha_fs::PrivateDirectory;
use iroha_parliament_ballot::wallet::local::prepare_enrollment_v1;

fn read_identity(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(BALLOT_CONTEXT_MAX_BYTES_V1 as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= BALLOT_CONTEXT_MAX_BYTES_V1,
        "identity frame exceeds the input bound"
    );
    Ok(bytes)
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [network, account, body_path, assignment, directory_path] = args.as_slice() else {
        bail!(
            "usage: parliament_credential_draft NETWORK_ID ACCOUNT_I105 BODY.nrt ASSIGNMENT_HEX WALLET_DIR"
        );
    };
    let network: NetworkId = network
        .to_str()
        .ok_or_eyre("invalid network identifier text")?
        .parse()?;
    let account = AccountId::parse_encoded(
        account
            .to_str()
            .ok_or_eyre("invalid account identifier text")?,
    )?;
    let body: BallotBodyContextV1 =
        norito::decode_canonical(&read_identity(Path::new(body_path))?)?;
    ensure!(
        network == body.network_id,
        "body context belongs to another network"
    );
    let assignment = AssignmentId::from_hex_str(
        assignment
            .to_str()
            .ok_or_eyre("invalid assignment identifier text")?,
    )?;
    let owner = PrivateDirectory::open_or_create(directory_path)?;
    let instruction = prepare_enrollment_v1(&owner, body, &account, &assignment)?;
    println!("{}", norito::json::to_json(&instruction)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha::config::Config;
    use iroha::data_model::governance::anonymous_ballot::ParliamentBallotBoardRecordV1;
    use iroha::data_model::governance::anonymous_ballot::{
        RegisterParliamentCredentialV1, RegistrationProofBytesV1,
    };
    use iroha_fs::PublishMode;
    use iroha_parliament_ballot::wallet::CREDENTIAL_SECRET_BYTES;

    fn body() -> BallotBodyContextV1 {
        let board: ParliamentBallotBoardRecordV1 = norito::decode_canonical(include_bytes!(
            "../../../fixtures/governance/anonymous_ballot_http_v1/board.nrt"
        ))
        .unwrap();
        board.context.body_context
    }

    #[test]
    fn registration_roundtrips_and_retries_keep_the_exact_credential_and_public_draft() -> Result<()>
    {
        let config = Config::load_file(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../defaults/client.toml"),
        )?;
        let temp = tempfile::tempdir()?;
        let owner = PrivateDirectory::open_or_create(temp.path().join("seat"))?;
        let assignment =
            AssignmentId::derive_checked_v1(body().election_attempt_id, &config.account)?;
        let first = prepare_enrollment_v1(&owner, body(), &config.account, &assignment)?;
        let secret = owner.read("credential", CREDENTIAL_SECRET_BYTES)?;
        let json = norito::json::to_json(&first)?;
        let draft: RegisterParliamentCredentialV1 = norito::json::from_str(&json)?;
        assert_eq!(draft, first);
        assert!(
            prepare_enrollment_v1(
                &owner,
                body(),
                &config.account,
                &AssignmentId::new([0x42; 32])
            )
            .is_err()
        );
        assert_eq!(
            prepare_enrollment_v1(&owner, body(), &config.account, &assignment)?,
            first
        );
        assert!(secret == owner.read("credential", CREDENTIAL_SECRET_BYTES)?);
        let other = &*iroha_test_samples::BOB_ID;
        assert_ne!(&config.account, other);
        assert!(prepare_enrollment_v1(&owner, body(), other, &assignment).is_err());
        let mut altered = first.clone();
        altered.election_attempt_id =
            iroha::data_model::governance::types::BodyElectionAttemptId::new([0x33; 32]);
        owner.write_atomic(
            "registration.nrt",
            &norito::encode_canonical(&altered)?,
            PublishMode::Replace,
        )?;
        assert!(prepare_enrollment_v1(&owner, body(), &config.account, &assignment).is_err());
        Ok(())
    }

    #[test]
    fn simultaneous_distinct_enrollments_cannot_share_a_credential_directory() -> Result<()> {
        let config = Config::load_file(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../defaults/client.toml"),
        )?;
        let temp = tempfile::tempdir()?;
        let owner = PrivateDirectory::open_or_create(temp.path().join("seat"))?;
        let start = std::sync::Barrier::new(2);
        let callers = [&config.account, &*iroha_test_samples::BOB_ID];
        assert_ne!(callers[0], callers[1]);
        let assignments = callers.map(|account| {
            (
                account,
                AssignmentId::derive_v1(body().election_attempt_id, account),
            )
        });
        let results = std::thread::scope(|scope| {
            let calls = assignments.each_ref().map(|(account, id)| {
                let (owner, start) = (&owner, &start);
                scope.spawn(move || {
                    start.wait();
                    prepare_enrollment_v1(owner, body(), account, id)
                })
            });
            calls.map(|thread| thread.join().expect("registration worker completed"))
        });
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        for ((account, id), result) in assignments.iter().zip(results) {
            let resumed = prepare_enrollment_v1(&owner, body(), account, id);
            match result {
                Ok(original) => assert_eq!(resumed?, original),
                Err(_) => assert!(resumed.is_err()),
            }
        }
        Ok(())
    }

    #[test]
    fn only_bounded_body_frames_are_read() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("body.nrt");
        let bytes = norito::encode_canonical(&body())?;
        std::fs::write(&path, &bytes)?;
        assert_eq!(read_identity(&path)?, bytes);
        std::fs::write(&path, vec![0; BALLOT_CONTEXT_MAX_BYTES_V1 + 1])?;
        assert!(read_identity(&path).is_err());
        Ok(())
    }

    #[test]
    fn preexisting_credential_without_enrollment_is_preserved_and_refused() -> Result<()> {
        let config = Config::load_file(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../defaults/client.toml"),
        )?;
        let temp = tempfile::tempdir()?;
        let owner = PrivateDirectory::open_or_create(temp.path().join("seat"))?;
        owner.write_atomic(
            "credential",
            &[0x65; CREDENTIAL_SECRET_BYTES],
            PublishMode::CreateNew,
        )?;
        assert!(
            prepare_enrollment_v1(
                &owner,
                body(),
                &config.account,
                &AssignmentId::derive_v1(body().election_attempt_id, &config.account)
            )
            .is_err()
        );
        assert_eq!(
            owner
                .read("credential", CREDENTIAL_SECRET_BYTES)?
                .as_slice(),
            &[0x65; CREDENTIAL_SECRET_BYTES]
        );
        assert!(
            owner
                .read_optional("registration.nrt", RegistrationProofBytesV1::LENGTH + 4096)?
                .is_none()
        );
        Ok(())
    }
}
