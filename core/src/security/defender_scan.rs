//! Quét virus bằng Windows Defender (cmdlet `Start-MpScan`). Chỉ đọc: Defender tự xử lý mối đe
//! dọa theo chính sách của nó; app chỉ bắt đầu quét và đọc lại danh sách phát hiện.

use serde::Serialize;

use crate::framework::{CancelToken, Error};
use crate::system::ScriptRunner;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanKind {
    Quick,
    Full,
}

impl ScanKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "quick" => Some(Self::Quick),
            "full" => Some(Self::Full),
            _ => None,
        }
    }

    pub fn script(self) -> &'static str {
        match self {
            Self::Quick => {
                "$ErrorActionPreference = 'Stop'\nStart-MpScan -ScanType QuickScan\n'OK'\n"
            }
            Self::Full => {
                "$ErrorActionPreference = 'Stop'\nStart-MpScan -ScanType FullScan\n'OK'\n"
            }
        }
    }
}

/// Dừng quét đang chạy (khi người dùng bấm Dừng). Không bắt buộc thành công.
pub const CANCEL_SCRIPT: &str = "$ErrorActionPreference = 'SilentlyContinue'\n\
$exe = Join-Path $env:ProgramFiles 'Windows Defender\\MpCmdRun.exe'\n\
if (Test-Path -LiteralPath $exe) { & $exe -Cancel | Out-Null }\n'OK'\n";

const STATUS_SCRIPT: &str = "$ErrorActionPreference = 'Stop'\n\
try { $s = Get-MpComputerStatus; \"S|$($s.AntivirusEnabled)|$($s.RealTimeProtectionEnabled)|$($s.AntivirusSignatureAge)\" } catch { 'S|ERR' }\n\
$names = @{}\n\
try { Get-MpThreat | ForEach-Object { $names[[string]$_.ThreatID] = $_.ThreatName } } catch { }\n\
try { Get-MpThreatDetection | Sort-Object InitialDetectionTime -Descending | Select-Object -First 20 | ForEach-Object {\n\
  $n = $names[[string]$_.ThreatID]; if (-not $n) { $n = 'Mối đe dọa #' + $_.ThreatID }\n\
  $r = (@($_.Resources) -join ';') -replace '\\|', '/'\n\
  \"T|$($n -replace '\\|','/')|$($_.InitialDetectionTime.ToString('yyyy-MM-dd HH:mm'))|$r\" } } catch { }\n";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Threat {
    pub name: String,
    pub time: String,
    pub resource: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DefenderReport {
    /// Defender dùng được (không bị thay bằng phần mềm diệt virus khác / bị tắt hẳn).
    pub available: bool,
    pub antivirus_enabled: bool,
    pub realtime_enabled: bool,
    pub signature_age_days: Option<u32>,
    pub threats: Vec<Threat>,
}

pub fn parse_report(output: &str) -> DefenderReport {
    let mut r = DefenderReport::default();
    for line in output.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("S|") {
            let f: Vec<&str> = rest.split('|').collect();
            if f.len() >= 3 {
                r.available = true;
                r.antivirus_enabled = f[0].eq_ignore_ascii_case("true");
                r.realtime_enabled = f[1].eq_ignore_ascii_case("true");
                r.signature_age_days = f[2].parse().ok();
            }
        } else if let Some(rest) = line.strip_prefix("T|") {
            let mut f = rest.splitn(3, '|');
            if let (Some(n), Some(t), Some(res)) = (f.next(), f.next(), f.next()) {
                r.threats.push(Threat {
                    name: n.chars().take(120).collect(),
                    time: t.chars().take(20).collect(),
                    resource: res.chars().take(300).collect(),
                });
            }
        }
    }
    r
}

/// Đọc trạng thái Defender và các mối đe dọa gần đây (chỉ đọc).
pub fn read_report(run: &dyn ScriptRunner, cancel: &CancelToken) -> Result<DefenderReport, Error> {
    let r = run.run(STATUS_SCRIPT, cancel)?;
    Ok(parse_report(&r.output))
}

/// Quét xong thì đọc kết quả. `scan_run` nên có thời hạn dài; `read_run` thời hạn thường.
pub fn scan(
    kind: ScanKind,
    scan_run: &dyn ScriptRunner,
    read_run: &dyn ScriptRunner,
    cancel: &CancelToken,
) -> Result<DefenderReport, Error> {
    let status = read_report(read_run, cancel)?;
    if !status.available || !status.antivirus_enabled {
        return Err(Error::other(
            "Windows Defender đang tắt hoặc đã được thay bằng phần mềm diệt virus khác, nên không quét \
             bằng Defender được. Hãy dùng phần mềm diệt virus đang cài trên máy.",
        ));
    }
    let r = match scan_run.run(kind.script(), cancel) {
        Err(Error::Cancelled) => {
            let _ = read_run.run(CANCEL_SCRIPT, &CancelToken::new());
            return Err(Error::Cancelled);
        }
        other => other?,
    };
    if r.exit_code != 0 {
        return Err(Error::other(format!(
            "Defender không quét được: {}",
            r.error.trim()
        )));
    }
    read_report(read_run, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::PowerShellOutput;

    fn ok(s: &str) -> Result<PowerShellOutput, Error> {
        Ok(PowerShellOutput {
            exit_code: 0,
            output: s.into(),
            error: String::new(),
            timed_out: false,
        })
    }

    const SAMPLE: &str =
        "S|True|True|2\nT|Trojan:Win32/X|2026-01-02 10:30|file:_C:\\a\\b.exe;x\nrác\n";

    #[test]
    fn parses_status_and_threats() {
        let r = parse_report(SAMPLE);
        assert!(r.available && r.antivirus_enabled && r.realtime_enabled);
        assert_eq!(r.signature_age_days, Some(2));
        assert_eq!(r.threats.len(), 1);
        assert_eq!(r.threats[0].name, "Trojan:Win32/X");
        assert!(r.threats[0].resource.contains("b.exe"));
        assert!(!parse_report("S|ERR").available);
    }

    #[test]
    fn scan_runs_and_reads_back() {
        let scan_run = |s: &str, _: &CancelToken| {
            assert!(s.contains("QuickScan"));
            ok("OK")
        };
        let read_run = |_: &str, _: &CancelToken| ok(SAMPLE);
        let r = scan(ScanKind::Quick, &scan_run, &read_run, &CancelToken::new()).unwrap();
        assert_eq!(r.threats.len(), 1);
    }

    #[test]
    fn refuses_when_defender_off_and_never_scans() {
        let scan_run = |_: &str, _: &CancelToken| -> Result<PowerShellOutput, Error> {
            panic!("không được quét")
        };
        let read_run = |_: &str, _: &CancelToken| ok("S|False|False|9");
        assert!(scan(ScanKind::Full, &scan_run, &read_run, &CancelToken::new()).is_err());
    }

    #[test]
    fn kinds() {
        assert_eq!(ScanKind::parse("quick"), Some(ScanKind::Quick));
        assert_eq!(ScanKind::parse("x"), None);
        assert!(ScanKind::Full.script().contains("FullScan"));
    }
}
