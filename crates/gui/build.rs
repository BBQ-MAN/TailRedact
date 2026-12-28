//! Windows exe에 아이콘과 버전 정보를 넣는다(다른 OS에서는 아무 일도 하지 않음).
fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("assets/icon.ico")
        .set("ProductName", "꼬리가림 (TailRedact)")
        .set("FileDescription", "꼬리가림 (TailRedact)")
        .compile()?;
    Ok(())
}
