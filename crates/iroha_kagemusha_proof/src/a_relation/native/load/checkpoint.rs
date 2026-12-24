//! Load's frame identity and session checks for the shared terminal checkpoint codec.

use ff::PrimeField;
use iroha_pasta::{Eq, msm::MemoryBudget};

use super::{Error, Prover, Session, Terminal};
use crate::a_relation::native::{
    artifact::KeyArtifact,
    checkpoint::terminal::{self, TerminalLayout, TerminalOwner},
};

type Payload = terminal::Payload<Prover>;

impl TerminalOwner for Prover {
    const FRAME: &'static str = "iroha.kagemusha.native.load.terminal_checkpoint.v1";

    fn terminal_key(&self) -> &KeyArtifact<Eq> {
        &self.terminal
    }
}

impl Prover {
    /// Derive the single terminal A payload identity/length from the installed key.
    /// Final Omega and whole producer-catalog authentication remain separate.
    ///
    /// # Errors
    /// The installed descriptor/key cannot define a canonical bounded payload.
    pub fn checkpoint_layouts(&self) -> Result<[TerminalLayout; 1], Error> {
        Ok([self.terminal_layout()?])
    }
}

impl Session<'_> {
    /// Canonically retain a genuine terminal A after completely re-verifying its
    /// proof, frame, carried Pallas claim and own opening under this session's key.
    ///
    /// # Errors
    /// Wrong original length, changed source/key/proof/frame/claim, canonical
    /// encoding or failed full native verification.
    pub fn encode_terminal_checkpoint(
        &self,
        terminal: &Terminal,
        budget: MemoryBudget,
    ) -> Result<Vec<u8>, Error> {
        self.encode_terminal_checkpoint_cancellable(terminal, budget, None)
    }
    /// Execute the same native check with an explicit operation signal.
    /// # Errors
    /// As the ordinary entry point, or cancellation without a partial verdict.
    pub fn encode_terminal_checkpoint_cancellable(
        &self,
        terminal: &Terminal,
        budget: MemoryBudget,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<Vec<u8>, Error> {
        iroha_pasta::CancellationToken::checkpoint(cancellation)?;
        let layout = self.prover.terminal_layout()?;
        if terminal.proof.len() != layout.proof_bytes() {
            return Err(Error::Input);
        }
        let checked = self.restore_terminal_cancellable(
            terminal.proof.clone(),
            &terminal.pallas.to_bytes(),
            budget,
            cancellation,
        )?;
        if checked.instances != terminal.instances
            || checked.predecessor_vesta.to_bytes() != terminal.predecessor_vesta.to_bytes()
            || checked.opening.g() != terminal.opening.g()
            || checked.opening.challenges() != terminal.opening.challenges()
            || checked.opening.source_k() != terminal.opening.source_k()
        {
            return Err(Error::Input);
        }
        Payload::encode(
            &layout,
            self.prepared.context_digest()?.to_repr(),
            checked.proof,
            checked.pallas.to_bytes(),
        )
    }

    /// Restore the terminal A from one exact canonical payload and completely
    /// verify its proof against the frame rederived from the retained session
    /// inputs and the decided carried Pallas claim.
    ///
    /// # Errors
    /// Truncation/trailing bytes, wrong key/context/length, noncanonical claim or
    /// failed proof/decide.
    pub fn restore_terminal_checkpoint(
        &self,
        bytes: &[u8],
        budget: MemoryBudget,
    ) -> Result<Terminal, Error> {
        self.restore_terminal_checkpoint_cancellable(bytes, budget, None)
    }
    /// Execute the same native check with an explicit operation signal.
    /// # Errors
    /// As the ordinary entry point, or cancellation without a partial verdict.
    pub fn restore_terminal_checkpoint_cancellable(
        &self,
        bytes: &[u8],
        budget: MemoryBudget,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<Terminal, Error> {
        iroha_pasta::CancellationToken::checkpoint(cancellation)?;
        let layout = self.prover.terminal_layout()?;
        let payload = Payload::decode(bytes, &layout, self.prepared.context_digest()?.to_repr())?;
        self.restore_terminal_cancellable(payload.proof, &payload.accumulator, budget, cancellation)
    }
}
