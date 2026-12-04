//! Chạy chương trình ngoài và PowerShell một cách an toàn.
//! Viết lại từ PCTool.Core/AppInstaller/ProcessRunner.cs và PCTool.Core/Windows (C#).

pub mod powershell;
pub mod process;
pub mod registry;

pub use powershell::{PowerShellOutput, PowerShellRunner, ScriptRunner};
pub use process::{ProcessOutput, ProcessRunner, SystemProcessRunner};

#[cfg(test)]
pub(crate) mod test_doubles;
