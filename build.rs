//! Embeds the app icon and version details in the exe.

fn main() {
    println!("cargo:rerun-if-changed=assets/battery-bar.ico");
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/battery-bar.ico");
    res.set("ProductName", "Battery Bar");
    res.set("FileDescription", "Battery Bar");
    res.compile().expect("couldn't embed the icon (is the Windows SDK installed?)");
}
