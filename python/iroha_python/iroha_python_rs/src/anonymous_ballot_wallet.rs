//! Local Parliament wallet jobs. Only public instruction and envelope bytes cross into Python.

use iroha_parliament_ballot::wallet::local::{self, LocalWalletErrorV1, LocalWalletJobV1};
use pyo3::{exceptions::PyRuntimeError, prelude::*, types::PyBytes};

fn refused(error: LocalWalletErrorV1) -> PyErr {
    PyRuntimeError::new_err(error.to_string())
}

/// The native job owns the worker and its publication decision, including cancellation on drop.
#[pyclass(frozen, module = "iroha_native._crypto")]
struct AnonymousBallotJobV1 {
    job: LocalWalletJobV1,
    registration: bool,
}

type WalletOutput = (Py<PyBytes>, Option<Py<PyBytes>>);

#[pymethods]
impl AnonymousBallotJobV1 {
    /// Suppress publication if the job has not already published.
    fn cancel(&self) -> bool {
        self.job.cancel()
    }

    /// Join without holding the GIL so another Python thread may cancel the job.
    fn finish(&self, py: Python<'_>) -> PyResult<WalletOutput> {
        let (result, frame) = py
            .detach(|| {
                let result = self.job.finish()?;
                let frame = self
                    .registration
                    .then(|| local::registration_frame_v1(&result))
                    .transpose()?;
                Ok((result, frame))
            })
            .map_err(refused)?;
        Ok((
            PyBytes::new(py, &result).unbind(),
            frame.map(|bytes| PyBytes::new(py, &bytes).unbind()),
        ))
    }
}

/// Prepare a public credential registration for a local enrollment.
#[pyfunction]
fn start_parliament_registration_v1(
    py: Python<'_>,
    directory: &str,
    network: &str,
    account: &str,
    body: &[u8],
    assignment: &str,
) -> PyResult<AnonymousBallotJobV1> {
    let job = py
        .detach(|| local::start_registration_v1(directory, network, account, body, assignment))
        .map_err(refused)?;
    Ok(AnonymousBallotJobV1 {
        job,
        registration: true,
    })
}

/// Render the complete native disclosure for the authenticated seal and public board.
#[pyfunction]
fn parliament_ballot_disclosure_v1(
    py: Python<'_>,
    network: &str,
    seal: &[u8],
    board: &[u8],
) -> PyResult<String> {
    py.detach(|| local::disclosure_v1(network, seal, board))
        .map_err(refused)
}

/// Lock the acknowledged choice and prepare a locally proved and stamped envelope.
#[pyfunction]
fn start_parliament_ballot_v1(
    py: Python<'_>,
    directory: &str,
    network: &str,
    seal: &[u8],
    board: &[u8],
    choice: &str,
    acknowledgement: &str,
) -> PyResult<AnonymousBallotJobV1> {
    let job = py
        .detach(|| local::start_ballot_v1(directory, network, seal, board, choice, acknowledgement))
        .map_err(refused)?;
    Ok(AnonymousBallotJobV1 {
        job,
        registration: false,
    })
}

pub(super) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<AnonymousBallotJobV1>()?;
    module.add_function(wrap_pyfunction!(start_parliament_registration_v1, module)?)?;
    module.add_function(wrap_pyfunction!(parliament_ballot_disclosure_v1, module)?)?;
    module.add_function(wrap_pyfunction!(start_parliament_ballot_v1, module)?)
}
