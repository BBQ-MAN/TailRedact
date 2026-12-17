//! 꼬리가림 명령행.

mod common;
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
}

fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    let r = match cli.cmd {
        Cmd::Scan(a) => scan_cmd::run(a),
    };
    match r {
        Ok(code) => code,
        Err(e) => {
            eprintln!("오류: {e:#}");
            std::process::ExitCode::from(2)
        }
    }
}
