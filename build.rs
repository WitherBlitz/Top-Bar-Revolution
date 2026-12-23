fn main() {
    println!("cargo:rerun-if-changed=assets/topbar.ico");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/topbar.ico");
    r.set("ProductName", "Top Bar Revolution").set("FileDescription", "Top Bar Revolution");
    r.compile().expect("the icon and version go in with the Windows SDK's rc.exe");
}
