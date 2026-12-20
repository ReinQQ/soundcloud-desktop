//! Build script embedding the coral-red SoundCloud icon and version metadata on Windows.

fn main() {
    let tracked = [
        "assets/icons/icon.ico",
        "assets/icons/icon-128.png",
        "assets/icons/icon-32.png",
        "assets/icons/app-icon.svg",
        "assets/fonts/Unbounded-Regular.ttf",
        "assets/fonts/Unbounded-Medium.ttf",
        "assets/fonts/Unbounded-SemiBold.ttf",
        "assets/fonts/Unbounded-Bold.ttf",
        "assets/fonts/JetBrainsMono-Regular.ttf",
        "assets/fonts/JetBrainsMono-Medium.ttf",
    ];
    for asset in tracked {
        println!("cargo:rerun-if-changed={asset}");
    }

    #[cfg(windows)]
    {
        let mut res = winres::WindowsResource::new();
        res.set_icon("assets/icons/icon.ico");
        res.set("ProductName", "SoundCloud");
        res.set("FileDescription", "SoundCloud Native Desktop Client");
        res.set("OriginalFilename", "soundcloud-desktop.exe");
        res.set("InternalName", "soundcloud-desktop");
        if let Err(err) = res.compile() {
            println!("cargo:warning=winres icon embedding skipped: {err}");
        }
    }
}
