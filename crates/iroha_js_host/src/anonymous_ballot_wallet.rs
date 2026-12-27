//! Opaque local Parliament wallet jobs. Only the public result crosses the N-API boundary.

use std::sync::Arc;

use iroha_data_model::governance::anonymous_ballot::{
    BALLOT_BOARD_RECORD_MAX_BYTES_V1, BALLOT_CONTEXT_MAX_BYTES_V1,
};
use iroha_parliament_ballot::wallet::local::{self, LocalWalletErrorV1, LocalWalletJobV1};
use napi::{
    Env, JsString,
    bindgen_prelude::{Buffer, External, PromiseRaw},
};
use napi_derive::napi;

use crate::native_payment_workflow::PaymentInputBytes;

// Use the same bounded, synchronous, non-shared snapshot as the payment bridge.
// Never retain a JS view while the wallet worker owns its inputs.
type Body = PaymentInputBytes<BALLOT_CONTEXT_MAX_BYTES_V1>;
type Board = PaymentInputBytes<BALLOT_BOARD_RECORD_MAX_BYTES_V1>;

/// A TypeId-checked native handle. No job identifier, path or key is a capability.
pub struct ParliamentWalletJob {
    job: Arc<LocalWalletJobV1>,
    registration: bool,
}

/// The public registration JSON and its trusted local frame, or just the signed-off
/// anonymous envelope. No caller may use a result to reconstruct a job handle.
#[napi(object)]
pub struct ParliamentWalletResult {
    /// UTF-8 public instruction JSON for registration, canonical Norito for voting.
    pub bytes: Buffer,
    /// Exact local instruction bytes for checking an account-authenticated draft.
    pub expected_frame: Option<Buffer>,
}

fn refused(error: LocalWalletErrorV1) -> napi::Error {
    // The shared wallet provides a closed reason without raw IO or private path diagnostics.
    napi::Error::from_reason(error.to_string())
}

async fn on_worker<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, LocalWalletErrorV1> + Send + 'static,
) -> napi::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| napi::Error::from_reason("Parliament wallet worker failed"))?
        .map_err(refused)
}

// Reject oversize values before conversion allocates. Decode UTF-16 strictly so
// a lone surrogate never selects a different directory through replacement.
fn text(value: JsString<'_>, limit: usize) -> napi::Result<String> {
    if !(1..=limit).contains(&value.utf16_len()?) || value.utf8_len()? > limit {
        return Err(refused(LocalWalletErrorV1::Input));
    }
    let value = value
        .into_utf16()?
        .as_str()
        .map_err(|_| refused(LocalWalletErrorV1::Input))?;
    if value.contains('\0') {
        return Err(refused(LocalWalletErrorV1::Input));
    }
    Ok(value)
}

/// Start a registration for one authenticated invitation in the device's private directory.
#[napi(js_name = "parliamentWalletStartRegistrationV1")]
pub fn start_registration(
    directory: JsString<'_>,
    network: JsString<'_>,
    account: JsString<'_>,
    body: Body,
    assignment: JsString<'_>,
) -> napi::Result<External<ParliamentWalletJob>> {
    let job = local::start_registration_v1(
        &text(directory, 4096)?,
        &text(network, 128)?,
        &text(account, 4096)?,
        body.as_ref(),
        &text(assignment, 64)?,
    )
    .map_err(refused)?;
    Ok(External::new(ParliamentWalletJob {
        job: Arc::new(job),
        registration: true,
    }))
}

/// Check the seal and whole board before displaying the exact ballot disclosure locally.
#[napi(js_name = "parliamentWalletDisclosureV1")]
pub fn disclosure<'a>(
    env: &'a Env,
    network: JsString<'_>,
    seal: Board,
    board: Board,
) -> napi::Result<PromiseRaw<'a, String>> {
    let network = text(network, 128)?;
    env.spawn_future(on_worker(move || {
        local::disclosure_v1(&network, seal.as_ref(), board.as_ref())
    }))
}

/// Lock the acknowledged choice and start proving with the committed stamp difficulty.
#[napi(js_name = "parliamentWalletStartBallotV1")]
pub fn start_ballot(
    directory: JsString<'_>,
    network: JsString<'_>,
    seal: Board,
    board: Board,
    choice: JsString<'_>,
    acknowledgement: JsString<'_>,
) -> napi::Result<External<ParliamentWalletJob>> {
    let job = local::start_ballot_v1(
        &text(directory, 4096)?,
        &text(network, 128)?,
        seal.as_ref(),
        board.as_ref(),
        &text(choice, 7)?,
        &text(acknowledgement, 4096)?,
    )
    .map_err(refused)?;
    Ok(External::new(ParliamentWalletJob {
        job: Arc::new(job),
        registration: false,
    }))
}

/// Request publication suppression. The caller must still finish to observe cleanup.
#[napi(js_name = "parliamentWalletCancelV1")]
pub fn cancel(handle: &External<ParliamentWalletJob>) -> bool {
    handle.job.cancel()
}

/// Join the native worker off the JS thread and claim its public result exactly once.
#[napi(js_name = "parliamentWalletFinishV1")]
pub fn finish<'a>(
    env: &'a Env,
    handle: &External<ParliamentWalletJob>,
) -> napi::Result<PromiseRaw<'a, ParliamentWalletResult>> {
    let job = Arc::clone(&handle.job);
    let registration = handle.registration;
    env.spawn_future(on_worker(move || {
        let bytes = job.finish()?;
        let expected_frame = if registration {
            Some(Buffer::from(local::registration_frame_v1(&bytes)?))
        } else {
            None
        };
        Ok(ParliamentWalletResult {
            bytes: bytes.into(),
            expected_frame,
        })
    }))
}
