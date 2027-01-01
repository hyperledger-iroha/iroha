//! What a committee member signs about Solana (`specs/sccp.md` §4.13.6).
//!
//! A statement names no slot, endpoint or signer, so all honest members sign the same bytes
//! whenever they look. It is signed whole under the w3f transcript and never under `DST_SIG`,
//! which belongs to consensus votes.

use core::fmt;

use super::record::{SolanaRecordError, SolanaRecordV1};

/// First bytes of a record statement.
pub const RECORD_DOMAIN: &[u8; 21] = b"SCCP/SOLANA/RECORD/V1";
/// First bytes of a clock statement.
pub const CLOCK_DOMAIN: &[u8; 20] = b"SCCP/SOLANA/CLOCK/V1";
/// Clock statements exist only for multiples of this many seconds, so that members agree on one.
pub const CLOCK_STEP_SECONDS: u64 = 600;

/// The two networks that a statement binds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolanaStatementContextV1 {
    /// Taira's network id.
    pub network_id: [u8; 32],
    /// Taira's consensus instance.
    pub instance: [u8; 32],
    /// Genesis hash of the Solana cluster.
    pub genesis_hash: [u8; 32],
}

impl SolanaStatementContextV1 {
    fn statement(&self, domain: &[u8], body: [&[u8]; 2]) -> Vec<u8> {
        [
            domain,
            &self.network_id,
            &self.instance,
            &self.genesis_hash,
            body[0],
            body[1],
        ]
        .concat()
    }

    /// "A finalized account that `program` owns holds `data`."
    #[must_use]
    pub fn record(&self, program: &[u8; 32], data: &[u8]) -> Vec<u8> {
        self.statement(RECORD_DOMAIN, [program, data])
    }

    /// "The finalized clock has reached `seconds`"; `None` unless it is a positive multiple of
    /// [`CLOCK_STEP_SECONDS`].
    #[must_use]
    pub fn clock(&self, seconds: u64) -> Option<Vec<u8>> {
        (seconds != 0 && seconds % CLOCK_STEP_SECONDS == 0)
            .then(|| self.statement(CLOCK_DOMAIN, [&seconds.to_be_bytes(), &[]]))
    }
}

/// The program and route account of a Solana deployment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolanaDeploymentRefV1 {
    /// Address of the program.
    pub program: [u8; 32],
    /// Address of its route account.
    pub route: [u8; 32],
}

/// Why a member does not sign for an account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SolanaRefusal {
    /// Another program than the registered one owns the account.
    OtherOwner,
    /// The account is no event record.
    Record(SolanaRecordError),
    /// The record belongs to another route.
    OtherRoute,
}

impl fmt::Display for SolanaRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OtherOwner => {
                formatter.write_str("the registered program does not own the account")
            }
            Self::Record(error) => error.fmt(formatter),
            Self::OtherRoute => formatter.write_str("the record belongs to another route"),
        }
    }
}

impl std::error::Error for SolanaRefusal {}

impl SolanaDeploymentRefV1 {
    /// The statement that a member may sign about a finalized account with `owner` and `data`,
    /// when this deployment is registered.
    ///
    /// # Errors
    ///
    /// Refuses every account that is no event record of this deployment.
    pub fn signable(
        &self,
        context: &SolanaStatementContextV1,
        owner: &[u8; 32],
        data: &[u8],
    ) -> Result<Vec<u8>, SolanaRefusal> {
        if *owner != self.program {
            return Err(SolanaRefusal::OtherOwner);
        }
        if SolanaRecordV1::parse(data)
            .map_err(SolanaRefusal::Record)?
            .route
            != self.route
        {
            return Err(SolanaRefusal::OtherRoute);
        }
        Ok(context.record(&self.program, data))
    }
}

/// The newest clock statement that is true at `finalized_seconds`, if any.
#[must_use]
pub const fn newest_clock(finalized_seconds: u64) -> Option<u64> {
    match finalized_seconds - finalized_seconds % CLOCK_STEP_SECONDS {
        0 => None,
        seconds => Some(seconds),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solana::record::MINT_MAGIC;

    const CONTEXT: SolanaStatementContextV1 = SolanaStatementContextV1 {
        network_id: [1; 32],
        instance: [2; 32],
        genesis_hash: [3; 32],
    };

    #[test]
    fn statements_have_the_specified_layout() {
        let record = CONTEXT.record(&[4; 32], b"data");
        assert_eq!(record.len(), 21 + 4 * 32 + 4);
        assert_eq!(&record[..21], b"SCCP/SOLANA/RECORD/V1");
        assert_eq!(record[21..53], [1; 32]);
        assert_eq!(record[53..85], [2; 32]);
        assert_eq!(record[85..117], [3; 32]);
        assert_eq!(record[117..149], [4; 32]);
        assert_eq!(&record[149..], b"data");
        let clock = CONTEXT.clock(1_200).expect("a multiple of the step");
        assert_eq!(clock.len(), 20 + 3 * 32 + 8);
        assert_eq!(&clock[..20], b"SCCP/SOLANA/CLOCK/V1");
        assert_eq!(clock[116..], 1_200_u64.to_be_bytes());
    }

    #[test]
    fn every_binding_changes_the_statement() {
        let changed = [
            SolanaStatementContextV1 {
                network_id: [9; 32],
                ..CONTEXT
            },
            SolanaStatementContextV1 {
                instance: [9; 32],
                ..CONTEXT
            },
            SolanaStatementContextV1 {
                genesis_hash: [9; 32],
                ..CONTEXT
            },
        ];
        for context in changed {
            assert_ne!(
                context.record(&[4; 32], b"data"),
                CONTEXT.record(&[4; 32], b"data")
            );
            assert_ne!(context.clock(600), CONTEXT.clock(600));
        }
        assert_ne!(
            CONTEXT.record(&[5; 32], b"data"),
            CONTEXT.record(&[4; 32], b"data")
        );
    }

    #[test]
    fn members_sign_only_records_of_the_registered_deployment() {
        let deployment = SolanaDeploymentRefV1 {
            program: [4; 32],
            route: [5; 32],
        };
        let fields: [&[u8]; 5] = [
            MINT_MAGIC,
            &[5; 32],
            &1_000_u64.to_be_bytes(),
            &7_u64.to_be_bytes(),
            &[6; 32],
        ];
        let data = fields.concat();
        assert_eq!(
            deployment.signable(&CONTEXT, &[4; 32], &data),
            Ok(CONTEXT.record(&[4; 32], &data))
        );
        assert_eq!(
            deployment.signable(&CONTEXT, &[9; 32], &data),
            Err(SolanaRefusal::OtherOwner)
        );
        assert_eq!(
            deployment.signable(&CONTEXT, &[4; 32], &data[1..]),
            Err(SolanaRefusal::Record(SolanaRecordError::UnknownMagic))
        );
        let other = SolanaDeploymentRefV1 {
            route: [9; 32],
            ..deployment
        };
        assert_eq!(
            other.signable(&CONTEXT, &[4; 32], &data),
            Err(SolanaRefusal::OtherRoute)
        );
    }

    #[test]
    fn clocks_step_and_never_run_ahead() {
        for seconds in [0, 1, 599, 601] {
            assert_eq!(CONTEXT.clock(seconds), None, "{seconds}");
        }
        assert_eq!(newest_clock(599), None);
        for (now, expected) in [(600, 600), (1_199, 600), (1_200, 1_200)] {
            assert_eq!(newest_clock(now), Some(expected));
        }
    }
}
