//! Lastmessung: alle [`INTERVAL`] die Prozessliste mit verbrauchter CPU-Zeit und Kommandozeile;
//! daraus je Prozess der Anteil eines Kerns seit der vorigen Messung und die Gesamtauslastung.
//!
//! Unter Windows liefert sie ein einziges, dauerhaft laufendes PowerShell: Jeder Start kostet dort
//! über 2 s (Virenscanner), eine Abfrage im laufenden Prozess Zehntelsekunden. Kommandozeilen
//! holt es per CIM nur für neue Prozesse. Es beendet sich, sobald claude-tui nicht mehr läuft.
//! Sonst `ps` je Messung.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use super::broker::{Load, Proc};

pub const INTERVAL: Duration = Duration::from_secs(10);

/// Eine Zeile der Rohmessung: PID, verbrauchte CPU-Sekunden, Name, Kommandozeile.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub pid: u32,
    /// Elternprozess; 0, wenn unbekannt.
    pub ppid: u32,
    pub cpu: f64,
    pub name: String,
    pub cmd: String,
}

/// Startet die Messung im Hintergrund; `deliver` bekommt jede fertige Messung.
pub fn start(deliver: impl Fn(Load) + Send + 'static) {
    let _ = thread::Builder::new()
        .name("dispatch-load".into())
        .spawn(move || {
            let mut meter = Meter::default();
            if cfg!(windows) {
                // Endet das PowerShell unerwartet, nach einer Pause neu starten.
                loop {
                    let _ = run_powershell(&mut meter, &deliver);
                    thread::sleep(INTERVAL * 3);
                }
            } else {
                loop {
                    if let Some(samples) = run_ps() {
                        deliver(meter.measure(samples, Instant::now()));
                    }
                    thread::sleep(INTERVAL);
                }
            }
        });
}

/// Rechnet aufeinanderfolgende Messungen in Anteile um.
#[derive(Default)]
pub struct Meter {
    last: Option<(Instant, HashMap<u32, f64>)>,
}

impl Meter {
    pub fn measure(&mut self, samples: Vec<Sample>, now: Instant) -> Load {
        let cores = thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        let previous = self.last.take();
        let elapsed = previous
            .as_ref()
            .map(|(at, _)| now.saturating_duration_since(*at).as_secs_f64())
            .filter(|s| *s > 0.5);
        let mut total = 0.0;
        let procs = samples
            .iter()
            .map(|s| {
                let share = match (elapsed, &previous) {
                    (Some(secs), Some((_, before))) => {
                        // Neuer Prozess: alles Verbrauchte fiel in den Abstand.
                        let delta = (s.cpu - before.get(&s.pid).copied().unwrap_or(0.0)).max(0.0);
                        total += delta;
                        delta / secs
                    }
                    _ => 0.0,
                };
                Proc {
                    pid: s.pid,
                    ppid: s.ppid,
                    name: s.name.clone(),
                    cmd: s.cmd.clone(),
                    share,
                }
            })
            .collect();
        let cpu_percent = elapsed.map(|secs| (total / secs / cores * 100.0).min(100.0));
        self.last = Some((now, samples.iter().map(|s| (s.pid, s.cpu)).collect()));
        Load {
            at: now,
            cpu_percent,
            procs,
        }
    }
}

fn powershell_program() -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    PathBuf::from(root)
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe")
}

/// Je Messung eine Zeile `PID<Tab>Eltern-PID<Tab>Ticks<Tab>Name<Tab>Kommandozeile` je Prozess,
/// dann `.`. Eltern-PID und Kommandozeile stehen fest, sie kommen nur für neue Prozesse per CIM.
/// Ticks sind 100 ns.
fn script(parent: u32, interval: u64) -> String {
    format!(
        r#"$ErrorActionPreference='SilentlyContinue'
[Console]::OutputEncoding=[Text.Encoding]::UTF8
$cmd=@{{}}
$par=@{{}}
while($true){{
  if(-not (Get-Process -Id {parent})){{ exit }}
  $ps=Get-Process
  $new=@($ps | Where-Object {{ -not $cmd.ContainsKey($_.Id) }} | ForEach-Object {{ $_.Id }})
  if($new.Count -gt 0){{
    if($new.Count -gt 40){{ $q=Get-CimInstance Win32_Process }}
    else{{ $q=Get-CimInstance Win32_Process -Filter (($new | ForEach-Object {{ "ProcessId=$_" }}) -join ' OR ') }}
    foreach($c in $q){{ $cmd[[int]$c.ProcessId]=[string]$c.CommandLine; $par[[int]$c.ProcessId]=[int]$c.ParentProcessId }}
    foreach($i in $new){{ if(-not $cmd.ContainsKey($i)){{ $cmd[$i]=''; $par[$i]=0 }} }}
  }}
  $live=@{{}}
  $sb=New-Object System.Text.StringBuilder
  foreach($p in $ps){{
    $live[$p.Id]=1
    $line=[string]$p.Id+"`t"+[string]$par[$p.Id]+"`t"+[string]$p.TotalProcessorTime.Ticks+"`t"+$p.ProcessName+"`t"+($cmd[$p.Id] -replace '[\t\r\n]',' ')
    [void]$sb.AppendLine($line)
  }}
  foreach($k in @($cmd.Keys)){{ if(-not $live.ContainsKey($k)){{ $cmd.Remove($k); $par.Remove($k) }} }}
  [void]$sb.AppendLine('.')
  [Console]::Out.Write($sb.ToString())
  [Console]::Out.Flush()
  Start-Sleep -Seconds {interval}
}}
"#
    )
}

fn run_powershell(meter: &mut Meter, deliver: &impl Fn(Load)) -> Option<()> {
    // `-EncodedCommand` statt stdin: über stdin liest PowerShell mehrzeilige Blöcke unzuverlässig.
    let utf16: Vec<u8> = script(std::process::id(), INTERVAL.as_secs())
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let mut child = Command::new(powershell_program())
        .args(["-NoProfile", "-NonInteractive", "-EncodedCommand"])
        .arg(base64(&utf16))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let mut block = Vec::new();
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else {
            break;
        };
        if line == "." {
            deliver(meter.measure(std::mem::take(&mut block), Instant::now()));
        } else if let Some(sample) = parse_windows_line(&line) {
            block.push(sample);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Some(())
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn parse_windows_line(line: &str) -> Option<Sample> {
    let mut parts = line.splitn(5, '\t');
    let pid = parts.next()?.trim().parse().ok()?;
    let ppid = parts.next()?.trim().parse().unwrap_or(0);
    let ticks: f64 = parts.next()?.trim().parse().unwrap_or(0.0);
    let name = parts.next()?.to_string();
    let cmd = parts.next().unwrap_or_default().to_string();
    Some(Sample {
        pid,
        ppid,
        cpu: ticks / 10_000_000.0,
        name,
        cmd,
    })
}

fn run_ps() -> Option<Vec<Sample>> {
    let output = Command::new("ps")
        .args(["-A", "-o", "pid=,ppid=,time=,args="])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    Some(
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(parse_ps_line)
            .collect(),
    )
}

/// `  123     1 01:02:03 /usr/bin/prog args` (Linux: `[TT-]HH:MM:SS`, macOS: `M:SS.hh`).
fn parse_ps_line(line: &str) -> Option<Sample> {
    let mut parts = line.split_whitespace();
    let pid = parts.next()?.parse().ok()?;
    let ppid = parts.next()?.parse().ok()?;
    let cpu = parse_cpu_time(parts.next()?)?;
    let cmd = parts.collect::<Vec<_>>().join(" ");
    let program = cmd.split_whitespace().next().unwrap_or_default();
    let name = program.rsplit('/').next().unwrap_or(program).to_string();
    Some(Sample {
        pid,
        ppid,
        cpu,
        name,
        cmd,
    })
}

fn parse_cpu_time(text: &str) -> Option<f64> {
    let (days, rest) = match text.split_once('-') {
        Some((d, r)) => (d.parse::<f64>().ok()?, r),
        None => (0.0, text),
    };
    let mut secs = 0.0;
    for part in rest.split(':') {
        secs = secs * 60.0 + part.parse::<f64>().ok()?;
    }
    Some(days * 86_400.0 + secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn lines_are_parsed() {
        let sample =
            parse_windows_line("4711\t800\t25000000\tdotnet\tdotnet.exe MSBuild.dll /nodemode:1")
                .expect("Zeile");
        assert_eq!(sample.pid, 4711);
        assert_eq!(sample.ppid, 800);
        assert!((sample.cpu - 2.5).abs() < 1e-9);
        assert_eq!(sample.name, "dotnet");
        assert!(sample.cmd.contains("MSBuild.dll"));
        // Ohne Zugriff auf die CPU-Zeit bleibt sie leer.
        assert_eq!(
            parse_windows_line("4\t0\t\tSystem\t").map(|s| s.cpu),
            Some(0.0)
        );
        let ps = parse_ps_line("  99     1 1-00:01:02 /usr/bin/dotnet test x").expect("ps");
        assert_eq!(ps.pid, 99);
        assert!((ps.cpu - 86_462.0).abs() < 1e-9);
        assert_eq!(ps.name, "dotnet");
        assert_eq!(parse_cpu_time("0:01.50"), Some(1.5));
    }

    #[test]
    fn shares_come_from_the_difference_between_samples() {
        let mut meter = Meter::default();
        let now = Instant::now();
        let sample = |pid, cpu| Sample {
            pid,
            ppid: 0,
            cpu,
            name: "p".into(),
            cmd: String::new(),
        };
        let first = meter.measure(vec![sample(1, 100.0)], now);
        assert_eq!(first.cpu_percent, None);
        let second = meter.measure(
            vec![sample(1, 105.0), sample(2, 1.0)],
            now + Duration::from_secs(10),
        );
        assert!((second.procs[0].share - 0.5).abs() < 1e-9);
        assert!((second.procs[1].share - 0.1).abs() < 1e-9);
        assert!(second.cpu_percent.is_some_and(|c| c > 0.0));
    }
}
