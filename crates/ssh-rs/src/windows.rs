// Jobs on a Windows host, in the PowerShell that every one has (5.1).
//
// The command line is limited to 8191 characters there, and shows in the list
// of processes. So it holds only a line that reads the rest from the input:
// the launcher, the settings of the job and the script, each in Base64, which
// no code page can spoil.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;

use crate::job::{Job, JobId};

const BOOTSTRAP: &str = "$l=[Console]::In.ReadToEnd() -split '\\s+';\
    $s=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($l[0]));\
    & ([ScriptBlock]::Create($s)) $l[1] $l[2]";

// The same steps, and the same lines on the standard error, as the launcher
// for Unix. What is different:
// - the script file starts with a byte order mark: without it, PowerShell 5.1
//   reads the file in the code page of the system;
// - there are no process groups, so the processes are followed from parent to
//   child: taskkill does it on Windows, and .NET where that is missing.
const LAUNCHER: &str = r#"param($settings, $script)
$ErrorActionPreference = 'Stop'
$c = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($settings)) | ConvertFrom-Json
function Say($what) { [Console]::Error.Write([string][char]0x1e + $c.id + ' ' + $what + "`n") }
$d = Join-Path ([IO.Path]::GetTempPath()) ('ssh-job.' + $c.id)
$made = $false
try {
    if (Test-Path -LiteralPath $d) { throw "the folder $d exists" }
    [void](New-Item -ItemType Directory -Path $d)
    $made = $true
    $file = Join-Path $d 'script.ps1'
    $text = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($script))
    [IO.File]::WriteAllText($file, $text, (New-Object Text.UTF8Encoding $true))
    $i = New-Object Diagnostics.ProcessStartInfo
    $i.FileName = (Get-Process -Id $PID).Path
    $i.Arguments = '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' + $file + '" ' + $c.args
    $i.UseShellExecute = $false
    $i.RedirectStandardInput = $true
    foreach ($v in $c.variables.PSObject.Properties) { $i.EnvironmentVariables[$v.Name] = $v.Value }
    $p = [Diagnostics.Process]::Start($i)
} catch {
    if ($made) { Remove-Item -LiteralPath $d -Recurse -Force -ErrorAction SilentlyContinue }
    Say ('refused ' + ($_.Exception.Message -replace '\s+', ' '))
    exit 126
}
$p.StandardInput.Close()
[IO.File]::WriteAllText((Join-Path $d 'pid'), [string]$p.Id)
Say 'started'
$how = 'no'
if (-not $p.WaitForExit([int]$c.limit * 1000)) {
    $how = 'timeout'
    if (Get-Command taskkill -ErrorAction SilentlyContinue) { [void](taskkill /T /F /PID $p.Id 2>&1) } else { $p.Kill($true) }
    [void]$p.WaitForExit(10000)
}
if (Test-Path -LiteralPath (Join-Path $d 'stopped')) { $how = 'stopped' }
$code = if ($p.HasExited) { $p.ExitCode } else { 1 }
Remove-Item -LiteralPath $d -Recurse -Force -ErrorAction SilentlyContinue
Say "ended $code $how"
exit $code
"#;

const STOPPER: &str = r#"$d = Join-Path ([IO.Path]::GetTempPath()) 'ssh-job.ID'
$f = Join-Path $d 'pid'
if (-not (Test-Path -LiteralPath $f)) { exit 3 }
[IO.File]::WriteAllText((Join-Path $d 'stopped'), '')
$id = [int][IO.File]::ReadAllText($f)
if (Get-Command taskkill -ErrorAction SilentlyContinue) { [void](taskkill /T /F /PID $id 2>&1) } else { [Diagnostics.Process]::GetProcessById($id).Kill($true) }
exit 0
"#;

pub(crate) fn start(job: &Job) -> (String, Vec<u8>) {
    let args: Vec<String> = job.args.iter().map(|a| quote(a)).collect();
    let settings = serde_json::json!({
        "id": job.id.as_str(),
        "limit": job.limit.as_secs(),
        "args": args.join(" "),
        "variables": job.variables,
    });
    let input = format!(
        "{}\n{}\n{}\n",
        BASE64.encode(LAUNCHER),
        BASE64.encode(settings.to_string()),
        BASE64.encode(&job.script)
    );
    (powershell(BOOTSTRAP), input.into_bytes())
}

pub(crate) fn stop(id: &JobId) -> String {
    powershell(&STOPPER.replace("ID", id.as_str()))
}

// -EncodedCommand reads the same from cmd and from PowerShell, whichever is
// the shell of the account: Base64 of UTF-16.
fn powershell(command: &str) -> String {
    let utf16: Vec<u8> = command.encode_utf16().flat_map(u16::to_le_bytes).collect();
    format!(
        "powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {}",
        BASE64.encode(utf16)
    )
}

// One argument as Windows programs take a command line apart: in quotes, with
// the quotes inside escaped, and the backslashes before any quote doubled.
fn quote(arg: &str) -> String {
    let mut quoted = String::from('"');
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                quoted.push_str(&"\\".repeat(backslashes + 1));
                backslashes = 0;
            }
            _ => backslashes = 0,
        }
        quoted.push(c);
    }
    quoted.push_str(&"\\".repeat(backslashes));
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use super::*;
    use crate::job::Platform;

    fn decode(line: &str) -> String {
        let encoded = line.rsplit(' ').next().unwrap();
        let bytes = BASE64.decode(encoded).unwrap();
        let utf16: Vec<u16> = (bytes.as_chunks::<2>().0.iter())
            .map(|b| u16::from_le_bytes(*b))
            .collect();
        String::from_utf16(&utf16).unwrap()
    }

    #[test]
    fn the_command_line_is_short_and_holds_no_secret() {
        let job = Job {
            id: JobId::random(),
            platform: Platform::Windows,
            script: b"Get-Date".to_vec(),
            args: vec!["a b".to_string()],
            variables: BTreeMap::from([("TOKEN".to_string(), "s3cret".to_string())]),
            sudo: None,
            limit: Duration::from_secs(90),
            grace: Duration::from_secs(5),
        };
        let (line, input) = start(&job);
        assert!(line.len() < 8191, "{}", line.len());
        assert!(!decode(&line).contains("s3cret"));
        let input = String::from_utf8(input).unwrap();
        let parts: Vec<Vec<u8>> = (input.lines())
            .map(|line| BASE64.decode(line).unwrap())
            .collect();
        assert_eq!(parts[0], LAUNCHER.as_bytes());
        assert_eq!(parts[2], b"Get-Date");
        let settings: serde_json::Value = serde_json::from_slice(&parts[1]).unwrap();
        assert_eq!(settings["variables"]["TOKEN"], "s3cret");
        assert_eq!(settings["args"], "\"a b\"");
        assert_eq!(settings["limit"], 90);
        let line = stop(&job.id);
        assert!(line.len() < 8191 && decode(&line).contains(job.id.as_str()));
    }

    #[test]
    fn arguments_are_quoted_as_windows_reads_them() {
        assert_eq!(quote("plain"), r#""plain""#);
        assert_eq!(quote(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quote(r"C:\dir\"), r#""C:\dir\\""#);
        assert_eq!(quote(r#"\""#), r#""\\\"""#);
    }
}
