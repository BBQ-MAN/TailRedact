//! 꼬리가림 명령행.

mod common;
mod redact_cmd;
mod scan_cmd;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "tailredact",
    version,
    about = "PDF 개인정보 감지·삭제 도구 (꼬리가림)"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// PDF에서 개인정보를 찾아 보고한다(파일을 바꾸지 않음).
    Scan(scan_cmd::ScanArgs),
    /// 개인정보를 실제로 지운 PDF를 만든다(글자 제거 + 검은 상자 + 메타데이터 정리).
    Redact(redact_cmd::RedactArgs),
}

fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    let r = match cli.cmd {
        Cmd::Scan(a) => scan_cmd::run(a),
        Cmd::Redact(a) => {
            let det = a.detect.config();
            det.and_then(|d| redact_cmd::run(a, &d))
        }
    };
    match r {
        Ok(code) => code,
        Err(e) => {
            eprintln!("오류: {e:#}");
            std::process::ExitCode::from(2)
        }
    }
}
