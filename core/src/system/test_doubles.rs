//! Bộ chạy tiến trình giả cho kiểm thử: ghi lại lời gọi, trả kết quả định sẵn.

use std::sync::Mutex;
use std::time::Duration;

use super::{ProcessOutput, ProcessRunner};
use crate::framework::{CancelToken, Error};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessCall {
    pub program: String,
    pub args: Vec<String>,
    pub timeout: Duration,
}

pub struct FakeProcessRunner {
    result: Result<ProcessOutput, Error>,
    calls: Mutex<Vec<ProcessCall>>,
}

impl FakeProcessRunner {
    pub fn returning(result: Result<ProcessOutput, Error>) -> Self {
        Self {
            result,
            calls: Mutex::new(Vec::new()),
        }
    }

    pub fn ok(output: &str) -> Self {
        Self::returning(Ok(ProcessOutput {
            exit_code: 0,
            output: output.into(),
            error: String::new(),
            timed_out: false,
        }))
    }

    pub fn calls(&self) -> Vec<ProcessCall> {
        self.calls.lock().unwrap().clone()
    }
}

impl ProcessRunner for FakeProcessRunner {
    fn run(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
        _cancel: &CancelToken,
    ) -> Result<ProcessOutput, Error> {
        self.calls.lock().unwrap().push(ProcessCall {
            program: program.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            timeout,
        });
        self.result.clone()
    }
}
