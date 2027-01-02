//! Keep both the text and the output off the command line.

use std::io;
#[cfg(any(target_os = "macos", windows))]
use std::{
    path::Path,
    process::{Command, Stdio},
};

use futures_util::StreamExt;
#[cfg(any(target_os = "macos", windows))]
use tokio::io::AsyncReadExt;

use super::{Audio, Speech};

#[cfg(target_os = "macos")]
fn command(dir: &Path, chinese: bool) -> Command {
    let mut cmd = ade_proto::os::command("/usr/bin/say");
    cmd.current_dir(dir).args([
        "-v",
        if chinese { "Tingting" } else { "Samantha" },
        "-f",
        "text.txt",
        "--file-format=WAVE",
        "--data-format=LEI16@22050",
        "-o",
        "speech.wav",
    ]);
    cmd
}

#[cfg(windows)]
fn command(dir: &Path, chinese: bool) -> Command {
    let mut cmd = ade_proto::os::command("powershell.exe");
    cmd.current_dir(dir).env("TOMO_LANGUAGE", if chinese { "zh" } else { "en" }).args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Speech
$s = New-Object System.Speech.Synthesis.SpeechSynthesizer
try {
    $v = $s.GetInstalledVoices() | Where-Object {
        $_.Enabled -and $_.VoiceInfo.Culture.TwoLetterISOLanguageName -eq $env:TOMO_LANGUAGE
    } | Select-Object -First 1
    if ($v) { $s.SelectVoice($v.VoiceInfo.Name) }
    $s.SetOutputToWaveFile((Join-Path $PWD 'speech.wav'))
    $s.Speak([IO.File]::ReadAllText((Join-Path $PWD 'text.txt')))
} finally { $s.Dispose() }
"#,
    ]);
    cmd
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn speak(speech: Speech) -> Audio {
    async_stream::try_stream! {
        let dir = tempfile::tempdir()?;
        // An English voice stays silent at Chinese words, so the words decide too.
        let chinese = speech.voice.starts_with("zh-") || speech.text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
        tokio::fs::write(dir.path().join("text.txt"), speech.text).await?;
        let cmd = command(dir.path(), chinese);
        let status = tokio::process::Command::from(cmd)
            .kill_on_drop(true).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .status().await?;
        let mut file = tokio::fs::File::open(dir.path().join("speech.wav")).await?;
        // say can exit successfully with a header and no samples when speech is disabled.
        let len = file.metadata().await?.len();
        let mut buf = vec![0; len.min(16_384) as usize];
        file.read_exact(&mut buf).await?;
        if !status.success() || !buf.starts_with(b"RIFF") || buf.get(8..12) != Some(b"WAVE")
            || !buf.windows(8).any(|w| &w[..4] == b"data" && w[4..] != [0; 4])
        {
            Err(io::Error::other("no system audio"))?;
        }
        yield buf.into();
        loop {
            let mut buf = vec![0; 16_384];
            let n = file.read(&mut buf).await?;
            if n == 0 { break; }
            buf.truncate(n);
            yield buf.into();
        }
    }
    .boxed()
}

#[cfg(not(any(target_os = "macos", windows)))]
pub(super) fn speak(_: Speech) -> Audio {
    futures_util::stream::once(async { Err(io::Error::other("no system voice")) }).boxed()
}
