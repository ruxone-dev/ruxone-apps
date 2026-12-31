// SPDX-License-Identifier: GPL-2.0-or-later
#![allow(clippy::unwrap_used)]
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use super::*;

/// os-release as the official container images had it on 2026-12-30, only
/// the lines that are read.
const ARCH: &str = "NAME=\"Arch Linux\"\nPRETTY_NAME=\"Arch Linux\"\nID=arch\nBUILD_ID=rolling\n";
const FEDORA_44: &str = "NAME=\"Fedora Linux\"\nID=fedora\nVERSION_ID=44\nPRETTY_NAME=\"Fedora Linux 44 (Container Image)\"\n";
const FEDORA_45: &str = "NAME=\"Fedora Linux\"\nID=fedora\nVERSION_ID=45\nPRETTY_NAME=\"Fedora Linux 45 (Container Image)\"\n";
const UBUNTU_2604: &str = "PRETTY_NAME=\"Ubuntu 26.04.1 LTS\"\nNAME=\"Ubuntu\"\nVERSION_ID=\"26.04\"\nID=ubuntu\nID_LIKE=debian\n";
const UBUNTU_2610: &str = "PRETTY_NAME=\"Ubuntu 26.10\"\nNAME=\"Ubuntu\"\nVERSION_ID=\"26.10\"\nID=ubuntu\nID_LIKE=debian\n";
const DEBIAN_TESTING: &str = "PRETTY_NAME=\"Debian GNU/Linux forky/sid\"\nNAME=\"Debian GNU/Linux\"\nVERSION_CODENAME=forky\nID=debian\n";
const DEBIAN_13: &str = "PRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\nNAME=\"Debian GNU/Linux\"\nVERSION_ID=\"13\"\nID=debian\n";
const TUMBLEWEED: &str = "NAME=\"openSUSE Tumbleweed\"\n# VERSION=\"20261228\"\nID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\nVERSION_ID=\"20261228\"\nPRETTY_NAME=\"openSUSE Tumbleweed\"\n";

/// A recorded system in a folder of its own.
struct Recorded(PathBuf);

impl Recorded {
    fn new(name: &str, os: &str, kernel: &str) -> Self {
        let root = std::env::temp_dir().join(format!("ruxone-setup-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let r = Self(root);
        r.file("etc/os-release", os);
        r.file("proc/sys/kernel/osrelease", format!("{kernel}\n"));
        r.file("sys/firmware/acpi/x", "");
        r
    }

    fn file(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn secure_boot(&self, on: bool) {
        let var = "sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c";
        self.file(var, [6, 0, 0, 0, u8::from(on)]);
    }

    fn receiver(&self, product: &str, driver: Option<&str>) {
        let usb = "sys/bus/usb/devices";
        self.file(&format!("{usb}/1-2/idVendor"), "045e\n");
        self.file(&format!("{usb}/1-2/idProduct"), format!("{product}\n"));
        self.file(&format!("{usb}/1-2:1.0/bInterfaceNumber"), "00\n");
        if let Some(driver) = driver {
            let to = format!("../../drivers/{driver}");
            symlink(to, self.0.join(usb).join("1-2:1.0/driver")).unwrap();
        }
    }

    fn facts(&self) -> Facts {
        let mut facts = Facts::read(&self.0);
        facts.arch = "x86_64";
        facts
    }
}

impl Drop for Recorded {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn commands(advice: &Advice) -> String {
    let all: Vec<&str> = advice
        .steps
        .iter()
        .filter_map(|s| s.command.as_deref())
        .collect();
    all.join("\n")
}

#[test]
fn each_system_gets_its_driver() {
    for (at, (os, kernel, title, command)) in [
        (
            ARCH,
            "7.3.9-arch1-1",
            "Install ruxone",
            "git linux-headers\n",
        ),
        (ARCH, "6.18.70-1-lts", "Install ruxone-c", "makepkg -si"),
        (
            ARCH,
            "6.12.1-arch1-1",
            "Install ruxone-us",
            "pacman -S --needed git rust",
        ),
        (
            FEDORA_44,
            "7.3.10-100.fc44.x86_64",
            "Install ruxone",
            "ruxone-dkms ruxoned",
        ),
        (
            FEDORA_45,
            "7.3.10-200.fc45.x86_64",
            "Install ruxone",
            "sudo ruxone-fetch-firmware",
        ),
        (
            UBUNTU_2610,
            "7.3.0-23-generic",
            "Install ruxone",
            "linux-lib-rust-$(uname -r)",
        ),
        (
            UBUNTU_2604,
            "7.0.0-56-generic",
            "Install ruxone-c",
            "linux-headers-generic\n",
        ),
        (
            DEBIAN_TESTING,
            "7.3.9-amd64",
            "Install ruxone-c",
            "linux-headers-amd64",
        ),
        (
            DEBIAN_13,
            "6.12.1-amd64",
            "Install ruxone-us",
            "cd ruxone-us",
        ),
        (
            TUMBLEWEED,
            "7.3.9-1-default",
            "Install ruxone-c",
            "zypper addlock",
        ),
        (
            "ID=linuxmint\nID_LIKE=\"ubuntu debian\"\nVERSION_ID=\"23\"\n",
            "7.0.0-1",
            "Install ruxone-us",
            "cd ruxone-us",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let r = Recorded::new(&format!("each-{at}"), os, kernel);
        let facts = r.facts();
        assert!(facts.nothing_installed());
        assert_eq!(facts.secure_boot, Some(false));
        let advice = facts.advice();
        assert_eq!(advice.title, title, "{os}{kernel}");
        assert!(commands(&advice).contains(command), "{advice:#?}");
        assert!(!commands(&advice).contains("mokutil"), "{advice:#?}");

        // No kernel module with Secure Boot, on any system.
        r.secure_boot(true);
        let facts = r.facts();
        assert_eq!(facts.secure_boot, Some(true));
        assert_eq!(facts.advice().title, "Install ruxone-us", "{os}{kernel}");
        r.secure_boot(false);
        assert_eq!(r.facts().advice().title, title);
    }
}

/// The packages are for x86-64 only.
#[test]
fn another_processor_gets_no_packages() {
    let mut facts = Recorded::new("arm", FEDORA_45, "7.3.10-200.fc45.aarch64").facts();
    facts.arch = "aarch64";
    let advice = facts.advice();
    assert_eq!(advice.title, "Install ruxone-us");
    assert!(!commands(&advice).contains("dnf"), "{advice:#?}");
}

#[test]
fn image_based_systems_get_no_commands() {
    let r = Recorded::new("ostree", FEDORA_45, "7.3.10-200.fc45.x86_64");
    r.file("run/ostree-booted", "");
    let advice = r.facts().advice();
    assert_eq!(advice.title, "Install ruxone-us");
    assert!(advice.steps.is_empty(), "{advice:#?}");
    assert!(advice.text.contains("cannot be installed the usual way"));
}

#[test]
fn another_arch_kernel_needs_its_own_headers() {
    let r = Recorded::new("zen", ARCH, "7.3.9-zen1-1-zen");
    r.file("lib/modules/7.3.9-zen1-1-zen/pkgbase", "linux-zen\n");
    assert!(commands(&r.facts().advice()).contains("base-devel git linux-zen-headers\n"));
    // Nothing from a file gets into a command as it is.
    r.file("lib/modules/7.3.9-zen1-1-zen/pkgbase", "linux; reboot\n");
    assert!(commands(&r.facts().advice()).contains("base-devel git linux-headers\n"));
}

#[test]
fn secure_boot_is_what_the_kernel_makes_of_it() {
    let r = Recorded::new("sb", FEDORA_45, "7.3.10");
    let shim = "sys/firmware/efi/efivars/MokSBStateRT-605dab50-e046-4300-abb6-3dd810dd8b23";
    r.file("sys/firmware/efi/runtime", "");
    assert_eq!(r.facts().secure_boot, None, "EFI without an answer");
    let steps = r.facts().advice();
    assert_eq!(steps.title, "Install ruxone-us", "works either way");
    r.secure_boot(true);
    r.file(shim, [6, 0, 0, 0, 1]);
    assert_eq!(r.facts().secure_boot, Some(false), "switched off in shim");
    r.file(shim, [7, 0, 0, 0, 1]);
    assert_eq!(r.facts().secure_boot, Some(true), "not written by shim");
}

#[test]
fn modules_are_found_as_dkms_leaves_them() {
    let kernel = "7.3.10-200.fc45.x86_64";
    let r = Recorded::new("dkms", FEDORA_45, kernel);
    let dep = format!("lib/modules/{kernel}/modules.dep");
    r.file("usr/src/ruxone-c-0.2.0/dkms.conf", "");
    r.file(
        &dep,
        "kernel/drivers/net/wireless/mediatek/mt76/mt76x2/mt76x2u.ko.xz: kernel/a.ko.xz\n",
    );
    let facts = r.facts();
    assert_eq!(
        (facts.ruxone, facts.ruxone_c),
        (Module::Missing, Module::NotBuilt)
    );
    assert!(!facts.nothing_installed());
    let advice = facts.advice();
    assert_eq!(advice.title, "ruxone-c is installed");
    assert!(commands(&advice).contains(&format!("sudo dkms autoinstall -k {kernel}")));

    r.file(
        &dep,
        "extra/ruxone_c.ko.xz:\nupdates/dkms/hid-xpadneo.ko.zst: kernel/b.ko\n",
    );
    let facts = r.facts();
    assert_eq!(
        (facts.ruxone, facts.ruxone_c),
        (Module::Missing, Module::Installed)
    );
    assert_eq!(facts.xpadneo, Module::Installed);
    r.file("sys/module/ruxone_c/refcnt", "0");
    assert_eq!(r.facts().ruxone_c, Module::Loaded);
    let advice = r.facts().advice();
    assert!(advice.text.contains("ruxoned, which is not installed"));
    assert!(commands(&advice).ends_with("sudo dnf install ruxoned"));

    r.file("usr/bin/ruxoned", "");
    assert_eq!(r.facts().ruxoned, Service::Installed);
    r.file(
        "sys/fs/cgroup/system.slice/ruxoned.service/cgroup.procs",
        "",
    );
    assert_eq!(r.facts().ruxoned, Service::Running);
    let advice = r.facts().advice();
    assert_eq!(advice.text, "It is loaded. No adapter is plugged in.");
    assert!(advice.steps.is_empty());
}

#[test]
fn the_adapter_and_who_has_it() {
    let r = Recorded::new("usb", FEDORA_45, "7.3.10");
    let row = |r: &Recorded| r.facts().computer().pop().unwrap().1;
    assert_eq!(row(&r), "Not plugged in");
    // A Microsoft mouse is no receiver.
    r.receiver("0823", None);
    assert_eq!(row(&r), "Not plugged in");
    r.receiver("02fe", Some("mt76x2u"));
    assert_eq!(row(&r), "045e:02fe, taken by mt76x2u, a Wi-Fi driver");

    // Only the receivers that the Wi-Fi driver takes need the line.
    r.secure_boot(true);
    assert!(commands(&r.facts().advice()).contains("blacklist mt76x2u"));
    r.receiver("091e", None);
    assert!(!commands(&r.facts().advice()).contains("blacklist mt76x2u"));
}

#[test]
fn ruxone_us_waits_or_is_kept_out() {
    let r = Recorded::new("us", ARCH, "7.3.9-arch1-1");
    r.file("usr/bin/ruxone-usd", "");
    assert!(!r.facts().nothing_installed());
    let advice = r.facts().advice();
    assert_eq!(advice.title, "ruxone-us is installed");
    assert!(advice.steps.is_empty());
    r.receiver("02fe", Some("mt76x2u"));
    assert!(commands(&r.facts().advice()).contains("blacklist mt76x2u"));
}

#[test]
fn xone_is_kept() {
    let r = Recorded::new("xone", ARCH, "7.3.9-arch1-1");
    r.file(
        "lib/modules/7.3.9-arch1-1/modules.dep",
        "updates/dkms/xone_dongle.ko.zst:\n",
    );
    let facts = r.facts();
    assert!(facts.nothing_installed(), "of ours");
    let advice = facts.advice();
    assert_eq!(advice.title, "Keep xone if it works");
    assert!(advice.steps.is_empty());
    assert!(advice.links.contains(&XONE));
}

#[test]
fn ruxoned_alone_needs_a_module_or_goes() {
    let r = Recorded::new("alone", UBUNTU_2604, "7.0.0-56-generic");
    r.file("usr/bin/ruxoned", "");
    let advice = r.facts().advice();
    assert_eq!(advice.title, "Install ruxone-c");
    assert!(advice.steps.iter().any(|s| s.title == "Download one file"));
    // Secure Boot: the package of ruxone-us, not a build beside ruxoned.
    r.secure_boot(true);
    let advice = r.facts().advice();
    assert_eq!(advice.title, "Install ruxone-us");
    assert!(advice.text.contains("Secure Boot") && advice.text.contains("place of ruxoned"));
    assert!(commands(&advice).starts_with("sudo apt install ./*.deb\n"));
    r.file("etc/os-release", FEDORA_45);
    assert!(commands(&r.facts().advice()).contains("--allowerasing ruxone-us"));
}

/// What works stays, whatever else lies around.
#[test]
fn a_working_ruxone_us_is_left_alone() {
    let kernel = "7.3.9-arch1-1";
    let r = Recorded::new("works", ARCH, kernel);
    r.file("usr/bin/ruxone-usd", "");
    r.file("sys/fs/cgroup/system.slice/ruxone-us.service/x", "");
    r.receiver("02fe", Some("usbfs"));
    let fine = |r: &Recorded| {
        let advice = r.facts().advice();
        assert_eq!(advice.title, "ruxone-us is installed");
        assert!(advice.steps.is_empty(), "{advice:#?}");
        assert!(
            advice
                .text
                .contains("ruxone is installed too, but not in use")
        );
    };
    r.file("usr/src/ruxone-0.1.0/dkms.conf", "");
    fine(&r);
    r.file(
        &format!("lib/modules/{kernel}/modules.dep"),
        "updates/dkms/ruxone.ko.zst:\n",
    );
    fine(&r);
    // Not running, but the module cannot load either.
    fs::remove_dir_all(r.0.join("sys/fs")).unwrap();
    fs::remove_dir_all(r.0.join("sys/bus")).unwrap();
    assert_eq!(r.facts().advice().title, "ruxone is installed");
    r.secure_boot(true);
    fine(&r);
    r.secure_boot(false);
    r.file(
        "etc/modprobe.d/ruxone-us.conf",
        "blacklist mt76x2u\ninstall ruxone /bin/false\n",
    );
    fine(&r);
    // Without ruxone-us that line is what is wrong.
    fs::remove_file(r.0.join("usr/bin/ruxone-usd")).unwrap();
    let text = r.facts().advice().text;
    assert!(
        text.contains("A line in /etc/modprobe.d/ruxone-us.conf keeps it"),
        "{text}"
    );
}

#[test]
fn the_module_at_work_counts() {
    let r = Recorded::new("both", ARCH, "7.3.9-arch1-1");
    r.file("usr/bin/ruxoned", "");
    r.file("sys/fs/cgroup/system.slice/ruxoned.service/x", "");
    r.file("usr/src/ruxone-0.1.0/dkms.conf", "");
    r.file("sys/module/ruxone_c/x", "");
    r.receiver("02fe", Some("ruxone_c"));
    let advice = r.facts().advice();
    assert_eq!(advice.title, "ruxone-c is installed");
    assert!(advice.text.contains("has the adapter") && advice.text.contains("Keep only one"));
    assert_eq!(commands(&advice), "", "no build of a second driver");
}

#[test]
fn a_loaded_module_without_the_adapter_is_not_fine() {
    let r = Recorded::new("loaded", ARCH, "7.3.9-arch1-1");
    r.file("usr/bin/ruxoned", "");
    r.file("sys/module/ruxone/x", "");
    r.file("sys/module/xone_dongle/x", "");
    r.receiver("02fe", Some("xone-dongle"));
    let text = r.facts().advice().text;
    for part in [
        "does not have the adapter",
        "xone is installed too",
        "ruxoned, which the apps need, is not running",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
}

#[test]
fn a_module_that_is_not_built() {
    let r = Recorded::new("rust", UBUNTU_2610, "7.3.0-24-generic");
    r.file("usr/src/ruxone-0.2.0/dkms.conf", "");
    r.file("usr/bin/ruxoned", "");
    assert_eq!(
        commands(&r.facts().advice()),
        "sudo apt install linux-lib-rust-7.3.0-24-generic\nsudo dpkg --configure -a\nsudo dkms autoinstall -k 7.3.0-24-generic"
    );
    // DKMS skips a kernel that is too old, so building is no advice.
    r.file("etc/os-release", ARCH);
    r.file("proc/sys/kernel/osrelease", "6.18.70-1-lts\n");
    let advice = r.facts().advice();
    assert!(advice.text.contains("does not support the kernel"));
    assert!(advice.steps.is_empty());
    assert!(advice.links.contains(&Driver::RuxoneC.changing()));
}

#[test]
fn a_kernel_without_rust_gets_the_c_driver() {
    let r = Recorded::new("norust", ARCH, "7.3.9-custom");
    let config = "lib/modules/7.3.9-custom/build/include/config/auto.conf";
    r.file(config, "CONFIG_USB=y\nCONFIG_RUST=y\n");
    assert_eq!(r.facts().advice().title, "Install ruxone");
    r.file(config, "CONFIG_USB=y\n");
    assert_eq!(r.facts().advice().title, "Install ruxone-c");
}

#[test]
fn a_read_only_system_is_seen() {
    let ro = "/dev/a / btrfs rw,ro 0 0\n";
    assert!(read_only(ro));
    assert!(!read_only("/dev/a / ext4 rw,errors=remount-ro 0 0\n"));
    assert!(!read_only(&format!("{ro}/dev/b /usr ext4 rw 0 0\n")));
    assert!(!read_only(""));
}

#[test]
fn xonedo_counts_as_xone() {
    let r = Recorded::new("xonedo", ARCH, "7.3.9-arch1-1");
    r.file("usr/src/xonedo-0.4/dkms.conf", "");
    let facts = r.facts();
    assert_eq!(facts.xone, Module::NotBuilt);
    // It cannot work now, so a new driver is the advice, after room is made.
    let advice = facts.advice();
    assert_eq!(advice.title, "Install ruxone");
    assert_eq!(advice.steps[0].title, "Make room for the driver");
}

/// The commands stand on ruxone.org, those for ruxone-us in its repository.
/// Skipped without a checkout of either beside this one.
#[test]
fn commands_are_the_published_ones() {
    let beside = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let read = |path: &str| fs::read_to_string(beside.join(path)).ok();
    let (Some(site), Some(us_readme), Some(us_install), Some(us_testing)) = (
        read("ruxone-website/site/index.html"),
        read("ruxone-us/README.md"),
        read("ruxone-us/docs/install.md"),
        read("ruxone-us/docs/testing.md"),
    ) else {
        eprintln!("skipping: no checkout of ruxone-website and ruxone-us");
        return;
    };
    let section = |summary: &str| {
        let from = site.split(&format!("<summary>{summary}")).nth(1);
        let own = from.and_then(|t| t.split("</details>").next());
        // The step about Secure Boot is the same for all.
        let last = site.split("<h3>Restart</h3>").nth(1);
        (own.unwrap().to_owned() + last.unwrap())
            .replace("&amp;", "&")
            .replace("&quot;", "\"")
            .replace("<code>", "\n")
            .replace("</code>", "\n")
    };
    let us = [us_readme, us_install, us_testing]
        .join("\n")
        .replace('`', "\n");
    let mut compared = 0;
    for (at, (os, kernel, summary)) in [
        (ARCH, "7.3.9-arch1-1", "Arch Linux"),
        (ARCH, "6.18.70-1-lts", "Arch Linux"),
        (FEDORA_45, "7.3.10", "Fedora"),
        (UBUNTU_2610, "7.3.0", "Ubuntu 26.10"),
        (UBUNTU_2604, "7.0.0", "Ubuntu 26.04"),
        (DEBIAN_TESTING, "7.3.9", "Debian testing"),
        (TUMBLEWEED, "7.3.9", "openSUSE Tumbleweed"),
    ]
    .into_iter()
    .enumerate()
    {
        for secure in [false, true] {
            let r = Recorded::new(&format!("site-{at}-{secure}"), os, kernel);
            r.secure_boot(secure);
            let advice = r.facts().advice();
            let page = if advice.title == "Install ruxone-us" {
                us.clone()
            } else {
                section(summary)
            };
            let commands = commands(&advice);
            for command in commands.lines() {
                assert!(
                    page.lines()
                        .any(|l| l.trim().trim_matches('|').trim() == command),
                    "not published: {command}"
                );
                compared += 1;
            }
        }
    }
    assert!(compared > 50, "{compared}");
}

/// A driver of ours that cannot run is no reason to give up a working xone.
#[test]
fn xone_at_work_beats_an_idle_module() {
    let kernel = "7.3.9-arch1-1";
    let r = Recorded::new("idle", ARCH, kernel);
    r.file("sys/module/xone_dongle/x", "");
    r.receiver("02fe", Some("xone-dongle"));
    r.file("usr/src/ruxone-0.1.0/dkms.conf", "");
    let kept = |r: &Recorded| {
        let advice = r.facts().advice();
        assert_eq!(advice.title, "Keep xone if it works");
        assert!(advice.steps.is_empty(), "{advice:#?}");
        assert!(
            advice
                .text
                .contains("ruxone is installed too, but not in use")
        );
    };
    kept(&r);
    r.file(
        &format!("lib/modules/{kernel}/modules.dep"),
        "updates/dkms/ruxone.ko.zst:\n",
    );
    r.file("etc/modprobe.d/x.conf", "install ruxone /bin/false\n");
    kept(&r);
}

#[test]
fn a_module_switched_off_gives_way_to_a_usable_one() {
    let kernel = "7.3.9-arch1-1";
    let r = Recorded::new("off", ARCH, kernel);
    r.file(
        &format!("lib/modules/{kernel}/modules.dep"),
        "updates/dkms/ruxone.ko.zst:\nupdates/dkms/ruxone_c.ko.zst:\n",
    );
    r.file("etc/modprobe.d/x.conf", "install ruxone /bin/false\n");
    assert_eq!(r.facts().advice().title, "ruxone-c is installed");
    r.file(
        "etc/modprobe.d/x.conf",
        "install ruxone /bin/false\ninstall ruxone_c /bin/false\n",
    );
    let advice = r.facts().advice();
    assert!(
        advice.text.contains("/etc/modprobe.d/x.conf"),
        "{advice:#?}"
    );
    assert!(!commands(&advice).contains("ruxoned"), "{advice:#?}");
}

/// 6.18 is supported by ruxone-c, 6.19 is not.
#[test]
fn the_kernel_between_is_not_supported() {
    let r = Recorded::new("619", ARCH, "6.19.8-arch1-1");
    assert_eq!(r.facts().advice().title, "Install ruxone-us");
    let r = Recorded::new("619f", FEDORA_44, "6.19.8-200.fc44.x86_64");
    r.file("usr/src/ruxone-c-0.2.0/dkms.conf", "");
    let advice = r.facts().advice();
    assert!(advice.text.contains("does not support the kernel"));
    assert!(advice.steps.is_empty(), "no service for it: {advice:#?}");
}

#[test]
fn a_build_for_secure_boot_restarts_once() {
    let r = Recorded::new("sbuild", FEDORA_45, "7.3.10-200.fc45.x86_64");
    r.file("usr/src/ruxone-0.2.0/dkms.conf", "");
    r.file("usr/bin/ruxoned", "");
    let again = |a: &Advice| a.steps.iter().any(|s| s.text.contains("restart again"));
    assert!(again(&r.facts().advice()));
    r.secure_boot(true);
    let advice = r.facts().advice();
    assert!(!again(&advice), "{advice:#?}");
    assert!(commands(&advice).contains("mokutil"));
}

#[test]
fn begun_steps_stay_until_the_service_answers() {
    use crate::Link::{NoService, Up};
    let r = Recorded::new("begun", ARCH, "7.3.9-arch1-1");
    let mut begun = Begun::default();
    begun.follow(&NoService, None, &r.facts());
    assert!(begun.stands_in(&NoService) && !begun.stands_in(&Up));
    let first = r.facts().advice();
    r.file("usr/src/ruxone-0.2.0/dkms.conf", "");
    let facts = r.facts();
    begun.follow(&NoService, None, &facts);
    assert_ne!(facts.advice(), first);
    assert_eq!(begun.advice(&facts), first);
    // A controller on a cable is no sign of a driver.
    let pads = crate::Status {
        pads: Some(crate::Pads::default()),
        ..crate::Status::default()
    };
    begun.follow(&Up, Some(&pads), &facts);
    begun.follow(&crate::Link::NoController, Some(&pads), &facts);
    assert_eq!(begun.advice(&facts), first);
    begun.follow(&Up, Some(&crate::Status::default()), &facts);
    begun.follow(&NoService, None, &facts);
    assert!(!begun.stands_in(&NoService), "installed, so no setup");
    assert_eq!(begun.advice(&facts), facts.advice());
}

/// The service answered before the installation was read, and went later.
#[test]
fn old_facts_begin_nothing() {
    use crate::Link::{NoService, Up};
    let r = Recorded::new("old", ARCH, "7.3.9-arch1-1");
    let before = r.facts();
    let mut begun = Begun::default();
    begun.follow(&NoService, None, &before);
    begun.follow(&Up, Some(&crate::Status::default()), &before);
    begun.follow(&NoService, None, &before);
    assert!(!begun.stands_in(&NoService));
    r.file("usr/bin/ruxone-usd", "");
    begun.facts_read();
    begun.follow(&NoService, None, &r.facts());
    assert!(!begun.stands_in(&NoService));
    // Removed: setup again, once that was read.
    begun.facts_read();
    begun.follow(&NoService, None, &before);
    assert!(begun.stands_in(&NoService));
}

#[test]
fn begun_follows_the_adapter_and_keeps_only_steps() {
    use crate::Link::NoService;
    let r = Recorded::new("later", ARCH, "7.3.9-arch1-1");
    let mut begun = Begun::default();
    begun.follow(&NoService, None, &r.facts());
    r.file("usr/src/ruxone-0.2.0/dkms.conf", "");
    r.receiver("02fe", None);
    let advice = begun.advice(&r.facts());
    assert_eq!(advice.title, "Install ruxone");
    assert!(!advice.text.contains("is plugged in"), "{advice:#?}");

    // "Keep xone" has no steps that could go on.
    let r = Recorded::new("keep", ARCH, "7.3.9-arch1-1");
    r.file("sys/module/xone_dongle/x", "");
    let mut begun = Begun::default();
    begun.follow(&NoService, None, &r.facts());
    assert!(begun.stands_in(&NoService));
    r.file("usr/bin/ruxone-usd", "");
    begun.follow(&NoService, None, &r.facts());
    assert!(!begun.stands_in(&NoService));
    assert_eq!(begun.advice(&r.facts()).title, "ruxone-us is installed");
}

#[test]
fn an_unbuilt_module_that_is_switched_off_says_so() {
    let r = Recorded::new("offnb", ARCH, "7.3.9-arch1-1");
    r.file("usr/src/ruxone-0.2.0/dkms.conf", "");
    r.file("etc/modprobe.d/x.conf", "install ruxone /bin/false\n");
    let text = r.facts().advice().text;
    assert!(text.contains("/etc/modprobe.d/x.conf"), "{text}");
}
