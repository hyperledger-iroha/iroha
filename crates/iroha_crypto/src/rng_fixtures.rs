//! Concrete deterministic and failing RNGs shared by unit tests.

use rand_core::{TryCryptoRng, TryRngCore};

pub(super) struct FailingTryRng {
    message: &'static str,
}

impl FailingTryRng {
    pub(super) const fn new(message: &'static str) -> Self {
        Self { message }
    }
}

#[derive(Debug)]
pub(super) struct FailingTryRngError {
    message: &'static str,
}

impl std::fmt::Display for FailingTryRngError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message)
    }
}

impl TryRngCore for FailingTryRng {
    type Error = FailingTryRngError;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        Err(FailingTryRngError {
            message: self.message,
        })
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        Err(FailingTryRngError {
            message: self.message,
        })
    }

    fn try_fill_bytes(&mut self, _dst: &mut [u8]) -> Result<(), Self::Error> {
        Err(FailingTryRngError {
            message: self.message,
        })
    }
}

impl TryCryptoRng for FailingTryRng {}

pub(super) struct FixedTryRng {
    byte: u8,
}

impl FixedTryRng {
    pub(super) const fn new(byte: u8) -> Self {
        Self { byte }
    }
}

impl TryRngCore for FixedTryRng {
    type Error = core::convert::Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        Ok(u32::from_le_bytes([self.byte; 4]))
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        Ok(u64::from_le_bytes([self.byte; 8]))
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), Self::Error> {
        dest.fill(self.byte);
        Ok(())
    }
}

impl TryCryptoRng for FixedTryRng {}
