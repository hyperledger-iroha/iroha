//! Shared output-capturing context for CLI unit tests.

use std::fmt::Display;

use eyre::Result;
use iroha_i18n::{Bundle, Language, Localizer};
use norito::json::JsonSerialize;

use crate::{CliOutputFormat, RunContext};

#[derive(Clone, Copy)]
enum JsonFailureMode {
    Return,
    Panic,
    Compact,
}

pub(crate) struct TestContext {
    output_format: CliOutputFormat,
    pub(crate) printed: Vec<String>,
    config: iroha::config::Config,
    i18n: Localizer,
    output_instructions: bool,
    json_failure_mode: JsonFailureMode,
}

impl TestContext {
    pub(crate) fn new(output_format: CliOutputFormat) -> Self {
        Self::with_config(output_format, crate::fallback_config())
    }

    pub(crate) fn with_config(
        output_format: CliOutputFormat,
        config: iroha::config::Config,
    ) -> Self {
        Self {
            output_format,
            printed: Vec::new(),
            config,
            i18n: Localizer::new(Bundle::Cli, Language::English),
            output_instructions: false,
            json_failure_mode: JsonFailureMode::Return,
        }
    }

    pub(crate) fn with_output_instructions(mut self) -> Self {
        self.output_instructions = true;
        self
    }

    pub(crate) fn with_panicking_json(mut self) -> Self {
        self.json_failure_mode = JsonFailureMode::Panic;
        self
    }

    pub(crate) fn with_compact_json(mut self) -> Self {
        self.json_failure_mode = JsonFailureMode::Compact;
        self
    }
}

impl RunContext for TestContext {
    fn config(&self) -> &iroha::config::Config {
        &self.config
    }

    fn transaction_metadata(&self) -> Option<&iroha::data_model::metadata::Metadata> {
        None
    }

    fn input_instructions(&self) -> bool {
        false
    }

    fn output_instructions(&self) -> bool {
        self.output_instructions
    }

    fn i18n(&self) -> &Localizer {
        &self.i18n
    }

    fn output_format(&self) -> CliOutputFormat {
        self.output_format
    }

    fn print_data<T>(&mut self, data: &T) -> Result<()>
    where
        T: JsonSerialize + ?Sized,
    {
        let rendered = match self.json_failure_mode {
            JsonFailureMode::Return => norito::json::to_json_pretty(data)?,
            JsonFailureMode::Panic => norito::json::to_json_pretty(data).expect("serialize json"),
            JsonFailureMode::Compact => {
                let bytes = norito::json::to_vec(data)?;
                String::from_utf8(bytes).map_err(|error| eyre::eyre!(error.to_string()))?
            }
        };
        self.printed.push(rendered);
        Ok(())
    }

    fn println(&mut self, data: impl Display) -> Result<()> {
        self.printed.push(data.to_string());
        Ok(())
    }
}
