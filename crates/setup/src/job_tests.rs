// SPDX-License-Identifier: GPL-2.0-or-later
#![allow(clippy::unwrap_used)]
use std::path::Path;
use std::sync::Mutex;

use super::*;
use crate::machine::Output;

const KERNEL: &str = "7.3.11-300.fc45.x86_64";
const COPR_FILE: &str = "[copr:copr.fedorainfracloud.org:vectorwpl:ruxone]\nname=x\nbaseurl=https://download.copr.fedorainfracloud.org/results/vectorwpl/ruxone/fedora-$releasever-$basearch/\ntype=rpm-md\nskip_if_unavailable=True\ngpgcheck=1\ngpgkey=https://download.copr.fedorainfracloud.org/results/vectorwpl/ruxone/pubkey.gpg\nrepo_gpgcheck=0\nenabled=1\nenabled_metadata=1\n";

/// A Fedora 45 whose package manager does what it is told, in a folder.
struct Fake {
    root: PathBuf,
    packages: Mutex<Vec<String>>,
    ran: Mutex<Vec<String>>,
    /// Packages that the plan has beside those asked for: name, action, source.
    extra: Vec<(&'static str, &'static str, &'static str)>,
    /// The kernel module cannot be built.
    no_build: bool,
    /// The package's own build was cut off.
    unbuilt: Mutex<bool>,
    no_network: bool,
    change_fails: bool,
    /// Installed packages without their files, as after a power cut.
    damaged: Mutex<Vec<String>>,
    /// Versions that the source has no more.
    outdated: Vec<&'static str>,
    /// Nor any newer ones.
    gone: bool,
    /// Built, but something it needs is missing.
    no_load: bool,
    free: u64,
}

impl Fake {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("ruxone-job-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let f = Self {
            root,
            packages: Mutex::new(vec!["bash".into(), "ruxone-setup".into()]),
            ran: Mutex::default(),
            extra: Vec::new(),
            no_build: false,
            unbuilt: Mutex::new(false),
            no_network: false,
            change_fails: false,
            damaged: Mutex::default(),
            outdated: Vec::new(),
            gone: false,
            no_load: false,
            free: 9_000_000,
        };
        f.file(
            "etc/os-release",
            "ID=fedora\nVERSION_ID=45\nPRETTY_NAME=\"Fedora Linux 45\"\n",
        );
        f.file("proc/sys/kernel/osrelease", KERNEL);
        f.file("sys/firmware/acpi/x", "");
        f.file("etc/yum.repos.d/other.repo", "[other]\nenabled=0\n");
        f
    }

    fn file(&self, path: &str, text: &str) {
        write(&self.root.join(path), text).unwrap();
    }

    fn has(&self, path: &str) -> bool {
        self.root.join(path).exists()
    }

    fn receiver(&self, driver: &str) {
        let usb = self.root.join("sys/bus/usb/devices");
        let _ = fs::remove_dir_all(&usb);
        self.file("sys/bus/usb/devices/1-2/idVendor", "045e\n");
        self.file("sys/bus/usb/devices/1-2/idProduct", "02fe\n");
        self.file("sys/bus/usb/devices/1-2:1.0/bInterfaceNumber", "00\n");
        std::os::unix::fs::symlink(
            format!("../../drivers/{driver}"),
            usb.join("1-2:1.0/driver"),
        )
        .unwrap();
    }

    fn secure_boot(&self) {
        let var = "sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c";
        fs::create_dir_all(self.root.join(var).parent().unwrap()).unwrap();
        fs::write(self.root.join(var), [6, 0, 0, 0, 1]).unwrap();
    }

    fn add(&self, package: &str) {
        let mut packages = self.packages.lock().unwrap();
        packages.retain(|p| p != package);
        packages.push(package.into());
        drop(packages);
        match package {
            "ruxone-us" => self.file("usr/bin/ruxone-usd", ""),
            "ruxoned" => self.file("usr/bin/ruxoned", ""),
            "ruxone-dkms" => self.file("usr/src/ruxone-0.2.0/dkms.conf", ""),
            _ => {}
        }
    }

    /// A new version has no version in what is asked for.
    fn offered(&self, package: &str) -> bool {
        let old = |o: &&str| package.starts_with(&format!("{o}-0")) || (self.gone && package == *o);
        !self.outdated.iter().any(old)
    }

    fn ran(&self, part: &str) -> bool {
        self.ran.lock().unwrap().iter().any(|r| r.contains(part))
    }

    fn installs(&self) -> Vec<String> {
        let mut all = self.packages.lock().unwrap().clone();
        all.retain(|p| p != "bash" && p != "ruxone-setup");
        all.sort();
        all
    }

    fn order(&self, driver: Driver) -> Order {
        Order {
            driver,
            terms: true,
            wifi: false,
            removes: self.preview(driver).removes,
        }
    }

    fn preview(&self, driver: Driver) -> Preview {
        self.job(&|_, _| {}).preview(driver)
    }

    fn job<'a>(&'a self, tell: &'a dyn Fn(Driver, Phase)) -> Job<'a> {
        Job {
            machine: self,
            tell,
        }
    }

    fn install(&self, order: &Order) -> Progress {
        self.job(&|_, _| {}).install(order, false)
    }

    /// The change that dnf was given: what goes and what comes.
    fn dnf(&self, args: &[&str]) -> (Vec<String>, Vec<String>) {
        let (mut goes, mut comes, mut install) = (Vec::new(), Vec::new(), false);
        let from = args.iter().position(|a| *a == "do").unwrap();
        // As dnf 5.4.6 has it.
        let own = |a: &&str| *a == "--downloadonly" || a.starts_with("--store=");
        assert!(!args[..from].iter().any(own), "an option of `do`");
        for a in &args[from + 1..] {
            match *a {
                "--action=remove" => install = false,
                "--action=install" | "--action=reinstall" | "--action=upgrade" => {
                    install = true;
                    for check in ["gpgcheck=1", "enabled=1", "gpgkey=file:///usr/share/"] {
                        let set = format!("--setopt={REPOSITORY}.{check}");
                        assert!(args[..from].iter().any(|a| a.starts_with(&set)), "{check}");
                    }
                }
                a if a.starts_with("--") => {}
                a if install => comes.push(a.to_owned()),
                a => goes.push(a.to_owned()),
            }
        }
        (goes, comes)
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Machine for Fake {
    fn root(&self) -> &Path {
        &self.root
    }

    fn run(&self, program: &str, args: &[&str]) -> Output {
        self.ran
            .lock()
            .unwrap()
            .push(format!("{program} {}", args.join(" ")));
        let (mut ok, mut text) = (true, String::new());
        match program {
            RPM if args[0] == "-qa" && args[2].contains("NEVRA") => {
                let nevra = |p: &String| format!("{p}-0.2.0-1.fc45.noarch");
                let all: Vec<_> = self.packages.lock().unwrap().iter().map(nevra).collect();
                text = all.join("\n");
            }
            RPM if args[0] == "-qa" => text = self.packages.lock().unwrap().join("\n"),
            RPM if args[0] == "-qf" => {
                let owner = match args[1] {
                    "/usr/bin/ruxone-usd" => "ruxone-us",
                    "/usr/bin/ruxoned" => "ruxoned",
                    p if p.starts_with("/usr/src/ruxone-0") => "ruxone-dkms",
                    _ => "",
                };
                ok = self.packages.lock().unwrap().iter().any(|p| p == owner);
            }
            RPM if args.contains(&"--qf") => text = "0.2.0".into(),
            RPM => {
                let packages = self.packages.lock().unwrap();
                ok = args[1..].iter().all(|a| packages.iter().any(|p| p == a));
            }
            "/usr/bin/df" => text = format!("Avail\n{}\n{}\n", self.free, self.free),
            "/usr/bin/timeout" if args.contains(&"--downloadonly") => {
                self.dnf(args);
                ok = !self.no_network;
            }
            "/usr/bin/timeout" if args.contains(&"do") => {
                assert_eq!(args[2], DNF);
                assert!(args.contains(&"--cacheonly"), "what was downloaded");
                let (goes, comes) = self.dnf(args);
                let row = |name: &str, action: &str, source: &str| {
                    format!(
                        "{{\"nevra\":\"{name}-0.2.0-1.fc45.noarch\",\"action\":\"{action}\",\"repo_id\":\"@stored_transaction({source})\"}}"
                    )
                };
                let again = args.contains(&"--action=reinstall");
                let action = if again { "Reinstall" } else { "Install" };
                let mut rows: Vec<String> = goes
                    .iter()
                    .map(|p| row(p, "Remove", "@System"))
                    .chain(comes.iter().filter(|p| self.offered(p)).map(|p| {
                        row(
                            p.trim_end_matches("-0.2.0-1.fc45.noarch"),
                            action,
                            REPOSITORY,
                        )
                    }))
                    .collect();
                rows.extend(self.extra.iter().map(|(n, a, s)| row(n, a, s)));
                let folder = args
                    .iter()
                    .find_map(|a| a.strip_prefix("--store=/"))
                    .unwrap();
                self.file(
                    &format!("{folder}/transaction.json"),
                    &format!("{{\"rpms\":[{}]}}", rows.join(",")),
                );
            }
            "/usr/bin/timeout" => {
                assert!(!self.has(UPDATE_STATE), "nothing old is left");
                ok = !self.no_network;
                if ok {
                    self.file(UPDATE_STATE, "status = \"download-complete\"\n");
                }
            }
            "/usr/bin/env" => {
                self.file(UPDATE_STATE, "status = \"ready\"\n");
                self.file(UPDATE_MARK, "");
            }
            DNF if args.contains(&"clean") && args.contains(&"offline") => {
                let _ = fs::remove_file(self.root.join(UPDATE_STATE));
                let _ = fs::remove_file(self.root.join(UPDATE_MARK));
            }
            "/usr/bin/systemd-inhibit" => {
                assert!(args.contains(&"--cacheonly"), "what was checked");
                assert!(!self.has(UPDATE_MARK), "updates that would be invalid now");
                ok = !self.change_fails;
                if ok {
                    let (goes, comes) = self.dnf(args);
                    self.packages.lock().unwrap().retain(|p| !goes.contains(p));
                    for gone in &goes {
                        let _ = match gone.as_str() {
                            "ruxone-us" => fs::remove_file(self.root.join("usr/bin/ruxone-usd")),
                            "ruxoned" => fs::remove_file(self.root.join("usr/bin/ruxoned")),
                            _ => Ok(()),
                        };
                    }
                    for p in comes.iter().filter(|p| self.offered(p)) {
                        let name = p.trim_end_matches("-0.2.0-1.fc45.noarch");
                        self.damaged.lock().unwrap().retain(|d| d != name);
                        self.add(name);
                    }
                }
            }
            "/usr/sbin/grubby" => text = format!("/boot/vmlinuz-{KERNEL}\n"),
            "/usr/sbin/modinfo" => {
                let whole = self.damaged.lock().unwrap().is_empty();
                ok = args[1] == KERNEL && whole && !self.no_build && !*self.unbuilt.lock().unwrap();
            }
            DKMS if args[0] == "install" => *self.unbuilt.lock().unwrap() = false,
            MODPROBE if args[0] == "-r" => {
                assert!(args[1] == "mt76x2u", "its file may be gone");
                let _ = fs::remove_dir_all(self.root.join("sys/module").join(args[1]));
            }
            RMMOD => {
                let _ = fs::remove_dir_all(self.root.join("sys/module").join(args[0]));
            }
            MODPROBE if self.no_load => ok = false,
            MODPROBE => self.file(&format!("sys/module/{}/x", args[0]), ""),
            _ => {}
        }
        Output { ok, text }
    }

    fn firmware(&self, product: &str) -> bool {
        let old = format!("usr/lib/firmware/xone_dongle_{product}.bin");
        assert!(!self.has(&old), "the service never replaces a file");
        if !self.no_network {
            self.file(&format!("usr/lib/firmware/xone_dongle_{product}.bin"), "x");
        }
        !self.no_network
    }

    fn wait(&self, _: Duration) {}
}

#[test]
fn a_new_computer_gets_ruxone() {
    let f = Fake::new("new");
    let seen = f.preview(Driver::Ruxone);
    assert_eq!(seen.refused, None);
    assert!(seen.removes.is_empty() && seen.needs_terms);
    let phases = Mutex::new(Vec::new());
    let tell = |_, p| phases.lock().unwrap().push(p);
    let end = f.job(&tell).install(&f.order(Driver::Ruxone), false);
    assert_eq!((end.phase, end.reason), (Phase::PlugIn, None));
    assert_eq!(
        *phases.lock().unwrap(),
        [
            Phase::Checking,
            Phase::Downloading,
            Phase::Installing,
            Phase::Firmware,
            Phase::Starting
        ]
    );
    assert_eq!(f.installs(), ["ruxone-dkms", "ruxoned"]);
    assert!(f.has(REPOSITORY_FILE) && !f.has(MODPROBE_FILE));
    assert_eq!(f.job(&tell).repository(), Ok(true), "its own file is fine");
    for product in RECEIVERS {
        assert!(f.has(&format!("usr/lib/firmware/xone_dongle_{product}.bin")));
    }
    // Again: nothing is left to do, and nothing goes wrong.
    assert!(!f.preview(Driver::Ruxone).needs_terms);
    assert_eq!(f.install(&f.order(Driver::Ruxone)).phase, Phase::PlugIn);
}

#[test]
fn the_receiver_is_ready_or_wants_a_replug() {
    let f = Fake::new("ready");
    f.receiver("ruxone");
    f.file("sys/class/ruxone/rx0/state", "ready\n");
    assert_eq!(f.install(&f.order(Driver::Ruxone)).phase, Phase::Ready);
    assert!(
        !f.has("usr/lib/firmware/xone_dongle_02e6.bin"),
        "only its own"
    );
    let f = Fake::new("replug");
    f.receiver("mt76x2u");
    f.file("sys/module/mt76x2u/x", "");
    assert_eq!(f.install(&f.order(Driver::RuxoneUs)).phase, Phase::Replug);
    assert!(f.has(MODPROBE_FILE) && !f.has("sys/module/mt76x2u"));
}

#[test]
fn changing_takes_the_other_driver_along() {
    let f = Fake::new("change");
    f.add("ruxone-us");
    f.add("ruxone-firmware");
    f.file(MODPROBE_FILE, MODPROBE_TEXT);
    for product in RECEIVERS {
        f.file(&format!("usr/lib/firmware/xone_dongle_{product}.bin"), "x");
    }
    let seen = f.preview(Driver::Ruxone);
    assert_eq!(seen.removes, ["ruxone-firmware", "ruxone-us"]);
    assert!(seen.needs_terms, "its files go with ruxone-firmware");
    let mut order = f.order(Driver::Ruxone);
    order.removes.pop();
    let end = f.install(&order);
    assert_eq!(end.reason, Some(Reason::Changed), "not what was agreed to");
    assert!(!f.ran("dnf"));
    assert_eq!(f.install(&f.order(Driver::Ruxone)).phase, Phase::PlugIn);
    assert_eq!(f.installs(), ["ruxone-dkms", "ruxoned"]);
    assert!(!f.has(MODPROBE_FILE), "ruxone does not need it");
    assert!(f.ran("--action=remove ruxone-firmware ruxone-us --action=install"));
    assert!(!f.ran("allowerasing"));
    // Its module is still loaded, though its files are gone.
    assert!(f.has("sys/module/ruxone"));
    assert_eq!(f.install(&f.order(Driver::RuxoneUs)).phase, Phase::PlugIn);
    assert!(!f.has("sys/module/ruxone"));
}

#[test]
fn xone_goes_when_agreed_and_its_firmware_stays() {
    let f = Fake::new("xone");
    for p in [
        "xone",
        "akmod-xone",
        "kmod-xone-7.3.11",
        "xone-firmware",
        "xonerator",
    ] {
        f.packages.lock().unwrap().push(p.into());
    }
    let seen = f.preview(Driver::Ruxone);
    assert_eq!(seen.removes, ["akmod-xone", "kmod-xone-7.3.11", "xone"]);
}

#[test]
fn a_module_that_cannot_be_built_gives_way_to_ruxone_us() {
    let mut f = Fake::new("build");
    f.no_build = true;
    let end = f.install(&f.order(Driver::Ruxone));
    assert_eq!(end.driver, Some(Driver::RuxoneUs));
    assert_eq!(end.phase, Phase::PlugIn);
    assert_eq!(f.installs(), ["ruxone-us"]);
    assert!(f.ran("dkms install ruxone/0.2.0"), "tried once more before");
}

#[test]
fn a_build_that_was_cut_off_is_made_up_for() {
    let f = Fake::new("cut");
    // As left by a power cut: the package is there, its last step is not done.
    f.add("ruxone-dkms");
    f.add("ruxoned");
    *f.unbuilt.lock().unwrap() = true;
    let end = f.install(&f.order(Driver::Ruxone));
    assert_eq!(
        (end.driver, end.phase),
        (Some(Driver::Ruxone), Phase::PlugIn)
    );
    assert!(f.ran("dkms add ruxone/0.2.0"));
    assert_eq!(f.installs(), ["ruxone-dkms", "ruxoned"]);
}

/// The power went while packages were being installed.
fn cut_off(name: &str) -> Fake {
    let f = Fake::new(name);
    for p in ["make", "kernel-devel", "ruxone-dkms", "ruxoned"] {
        f.add(p);
        f.damaged.lock().unwrap().push(p.into());
    }
    let nevra = |p: &str| format!("{p}-0.2.0-1.fc45.noarch");
    let noted = ["make", "gcc", "kernel-devel", "ruxone-dkms", "ruxoned"].map(nevra);
    Store::new(&f.root).note_packages(&noted).unwrap();
    f
}

#[test]
fn packages_damaged_by_a_power_cut_are_installed_again() {
    let f = cut_off("power");
    let told = Mutex::new(Vec::new());
    let tell = |_, p| told.lock().unwrap().push(p);
    let end = f.job(&tell).install(&f.order(Driver::Ruxone), false);
    assert_eq!(
        (end.driver, end.phase),
        (Some(Driver::Ruxone), Phase::PlugIn)
    );
    assert!(told.lock().unwrap().contains(&Phase::Repairing));
    assert!(f.damaged.lock().unwrap().is_empty());
    assert!(!f.ran("gcc-0"), "it was never installed");
    let store = Store::new(&f.root);
    assert!(store.unsafe_packages().is_empty() && f.ran("/usr/bin/sync"));
    // Once is enough.
    f.ran.lock().unwrap().clear();
    f.install(&f.order(Driver::Ruxone));
    assert!(!f.ran("--action=reinstall"));

    // A newer version does as well.
    let mut f = cut_off("power-newer");
    f.outdated = vec!["make"];
    assert_eq!(f.install(&f.order(Driver::Ruxone)).phase, Phase::PlugIn);
    assert!(f.ran("--action=upgrade make") && f.damaged.lock().unwrap().is_empty());

    // What nobody offers any more does not stop everything for ever.
    let mut f = cut_off("power-gone");
    f.outdated = vec!["make"];
    f.gone = true;
    f.damaged.lock().unwrap().retain(|d| d != "make");
    assert_eq!(f.install(&f.order(Driver::Ruxone)).phase, Phase::PlugIn);
    assert!(Store::new(&f.root).unsafe_packages().is_empty());

    // The headers of this kernel are gone from the source: a new kernel.
    let mut f = cut_off("power-kernel");
    f.outdated = vec!["kernel-devel"];
    f.file(UPDATE_STATE, "status = \"download-complete\"\n");
    let end = f.install(&f.order(Driver::Ruxone));
    assert_eq!(end.reason, Some(Reason::UpdatesWait));
    fs::remove_file(f.root.join(UPDATE_STATE)).unwrap();
    let end = f.install(&f.order(Driver::Ruxone));
    assert_eq!(end.phase, Phase::RestartToUpdate, "not forgotten");
    assert!(Store::new(&f.root).unsafe_packages().is_empty());
    assert!(!f.ran("--action=upgrade kernel-devel"));

    // Not without the network, and it is not forgotten.
    let mut f = cut_off("power-net");
    f.no_network = true;
    let end = f.install(&f.order(Driver::Ruxone));
    assert_eq!(end.reason, Some(Reason::PackageManager));
    assert_eq!(end.driver, Some(Driver::Ruxone), "nor another driver");
    assert_eq!(Store::new(&f.root).unsafe_packages().len(), 5);
    // A removal removes, nothing else, and leaves the note.
    f.ran.lock().unwrap().clear();
    let end = f.job(&|_, _| {}).remove(Driver::Ruxone);
    assert_eq!(end.phase, Phase::Removed);
    assert!(!f.ran("--action=reinstall") && !f.ran("--action=upgrade"));
    assert_eq!(Store::new(&f.root).unsafe_packages().len(), 5);
}

#[test]
fn a_change_is_noted_until_it_has_ended() {
    let mut f = Fake::new("noted");
    f.change_fails = true;
    let end = f.install(&f.order(Driver::Ruxone));
    assert_eq!(end.reason, Some(Reason::Transaction));
    let noted = Store::new(&f.root).unsafe_packages();
    assert!(noted.contains(&"ruxoned-0.2.0-1.fc45.noarch".to_owned()));
}

#[test]
fn a_module_that_does_not_load_wants_no_restart() {
    let mut f = Fake::new("load");
    f.no_load = true;
    let end = f.install(&f.order(Driver::Ruxone));
    assert_eq!(end.reason, Some(Reason::Load));
    // Built for the kernel of the next start only: a restart helps.
    f.file("proc/sys/kernel/osrelease", "7.3.10-300.fc45.x86_64");
    assert_eq!(f.install(&f.order(Driver::Ruxone)).phase, Phase::Restart);
}

#[test]
fn the_other_driver_is_named_in_the_progress() {
    let mut f = Fake::new("named");
    f.no_build = true;
    let told = Mutex::new(Vec::new());
    let tell = |d, p| told.lock().unwrap().push((d, p));
    f.job(&tell).install(&f.order(Driver::Ruxone), false);
    let told = told.lock().unwrap();
    let at = told.iter().position(|t| t.1 == Phase::Fallback).unwrap();
    assert!(told[at..].iter().all(|t| t.0 == Driver::RuxoneUs));
    assert_eq!(told[at + 1].1, Phase::Downloading, "said for a while");
}

#[test]
fn nothing_changes_when_it_should_not() {
    let refused = |name: &str, driver, prepare: &dyn Fn(&mut Fake)| {
        let mut f = Fake::new(name);
        prepare(&mut f);
        let end = f.install(&f.order(driver));
        assert_eq!(end.phase, Phase::Failed, "{name}");
        assert!(!f.ran("systemd-inhibit"), "{name}");
        end.reason.unwrap()
    };
    use Driver::{Ruxone, RuxoneUs};
    let r = refused("sb", Ruxone, &|f| f.secure_boot());
    assert_eq!(r, Reason::SecureBoot);
    let r = refused("old", Ruxone, &|f| {
        f.file("proc/sys/kernel/osrelease", "6.12.1-1.fc45.x86_64");
    });
    assert_eq!(r, Reason::Kernel);
    let r = refused("arch", RuxoneUs, &|f| f.file("etc/os-release", "ID=arch\n"));
    assert_eq!(r, Reason::System);
    let r = refused("source", RuxoneUs, &|f| f.file("usr/bin/ruxone-usd", ""));
    assert_eq!(r, Reason::FromSource);
    let r = refused("source2", RuxoneUs, &|f| {
        f.file("usr/src/xone-0.6.2/dkms.conf", "");
    });
    assert_eq!(r, Reason::FromSource);
    let r = refused("off", Ruxone, &|f| {
        f.file("etc/modprobe.d/x.conf", "install ruxone /bin/false\n");
    });
    assert_eq!(r, Reason::SwitchedOff);
    let r = refused("space", Ruxone, &|f| f.free = 1000);
    assert_eq!(r, Reason::Space);
    let r = refused("net", Ruxone, &|f| f.no_network = true);
    assert_eq!(r, Reason::PackageManager);
    // Something else would go, or our package would come from elsewhere.
    let r = refused("goes", Ruxone, &|f| {
        f.extra = vec![("gdm", "Remove", "@System")]
    });
    assert_eq!(r, Reason::Conflict);
    let r = refused("replaced", Ruxone, &|f| {
        f.extra = vec![("gdm", "Replaced", "@System")];
    });
    assert_eq!(r, Reason::Conflict);
    let r = refused("from", Ruxone, &|f| {
        f.extra = vec![("ruxone-us", "Install", "copr:somebody:else")];
    });
    assert_eq!(r, Reason::Conflict);
    // It would download from Microsoft by itself.
    let r = refused("terms", Ruxone, &|f| {
        f.extra = vec![("ruxone-firmware", "Install", REPOSITORY)];
    });
    assert_eq!(r, Reason::Conflict);
    let r = refused("wifi", RuxoneUs, &|f| {
        f.file("sys/bus/usb/devices/3-1/idVendor", "0e8d\n");
        f.file("sys/bus/usb/drivers/mt76x2u/3-1:1.0/x", "");
    });
    assert_eq!(r, Reason::Wifi);
}

#[test]
fn a_changed_repository_is_not_used() {
    let f = Fake::new("repo");
    let path = "etc/yum.repos.d/a.repo";
    f.file(path, COPR_FILE);
    let job = f.job(&|_, _| {});
    assert_eq!(job.repository(), Ok(true), "as dnf copr enable writes it");
    for (from, to) in [
        ("enabled=1\n", "enabled=0\n"),
        ("\ngpgcheck=1", "\ngpgcheck=0"),
        ("\ngpgcheck=1", ""),
        (
            "baseurl=https://download.copr",
            "baseurl=https://evil.example",
        ),
        ("ruxone/fedora-", "ruxone/../../x/fedora-"),
        ("ruxone/pubkey.gpg", "ruxone/other.gpg"),
        ("type=rpm-md", "metalink=https://evil.example"),
        ("type=rpm-md", "sslverify=0"),
        ("$basearch/\n", "$basearch/ https://evil.example/\n"),
        ("$basearch/\n", "$basearch/\n  https://evil.example/\n"),
    ] {
        let text = COPR_FILE.replacen(from, to, 1);
        assert_ne!(text, COPR_FILE);
        f.file(path, &text);
        assert_eq!(job.repository(), Err(Reason::RepositoryChanged), "{to}");
    }
    f.file(path, COPR_FILE);
    for (line, good) in [
        ("priority=5", true),
        ("enabled=0", false),
        ("gpgcheck=0", false),
    ] {
        let text = format!("[{REPOSITORY}]\n{line}\n");
        f.file("etc/dnf/repos.override.d/99-config_manager.repo", &text);
        assert_eq!(job.repository().is_ok(), good, "{line}");
    }
    // An override alone is no source.
    f.file(
        "etc/dnf/repos.override.d/99-config_manager.repo",
        &format!("[{REPOSITORY}]\n"),
    );
    fs::remove_file(f.root.join(path)).unwrap();
    assert_eq!(job.repository(), Ok(false));
}

#[test]
fn a_new_kernel_updates_the_system_first() {
    let mut f = Fake::new("kernel");
    f.extra = vec![("kernel-core", "Install", "updates")];
    let order = f.order(Driver::Ruxone);
    assert_eq!(f.install(&order).phase, Phase::RestartToUpdate);
    assert!(f.ran("dnf -y upgrade --offline") && !f.ran("systemd-inhibit"));
    assert!(f.ran("systemctl enable ruxone-setup-resume.service"));
    // Any restart installs them, not only one from the app.
    assert!(f.ran("env DNF_SYSTEM_UPGRADE_NO_REBOOT=1 /usr/bin/dnf -y offline reboot"));
    let store = Store::new(&f.root);
    assert_eq!(store.order(), Some(order.clone()));
    // Asked again before the restart: they are ready already.
    assert!(f.has(UPDATE_MARK));
    f.ran.lock().unwrap().clear();
    assert_eq!(f.install(&order).phase, Phase::RestartToUpdate);
    assert!(!f.ran("offline"));
    // Given up: they go with the order.
    f.job(&|_, _| {}).forget_order();
    assert!(!f.has(UPDATE_MARK) && !f.has(UPDATE_STATE) && f.ran("systemctl disable"));
    // Those of somebody else are left alone, also when only stored.
    f.file(UPDATE_STATE, "status = \"download-complete\"\n");
    f.ran.lock().unwrap().clear();
    assert_eq!(f.install(&order).reason, Some(Reason::UpdatesWait));
    f.file(UPDATE_STATE, "status = \"ready\"\n");
    f.file(UPDATE_MARK, "");
    assert_eq!(f.install(&order).reason, Some(Reason::UpdatesWait));
    assert!(!f.ran("offline"));
    fs::remove_file(f.root.join(UPDATE_MARK)).unwrap();
    // Ours, but the start could not install them: they are prepared anew.
    for left in ["ready", "transaction-incomplete", "download-incomplete"] {
        f.file(UPDATE_STATE, &format!("status = \"{left}\"\n"));
        assert_eq!(f.install(&order).phase, Phase::RestartToUpdate, "{left}");
        fs::remove_file(f.root.join(UPDATE_MARK)).unwrap();
        f.job(&|_, _| {}).forget_order();
    }
    // The update did not come: no second round, and no new kernel alone.
    let end = f.job(&|_, _| {}).install(&order, true);
    assert_eq!(end.reason, Some(Reason::Transaction));
    f.extra.clear();
    let end = f.job(&|_, _| {}).install(&order, true);
    assert_eq!(end.phase, Phase::PlugIn);
}

#[test]
fn a_change_of_mind_takes_the_updates_along() {
    let mut f = Fake::new("mind");
    f.extra = vec![("kernel-core", "Install", "updates")];
    let end = f.install(&f.order(Driver::Ruxone));
    assert_eq!(end.phase, Phase::RestartToUpdate);
    f.extra.clear();
    let end = f.install(&f.order(Driver::RuxoneUs));
    assert_eq!(end.phase, Phase::PlugIn);
    assert!(!f.has(UPDATE_MARK) && Store::new(&f.root).order().is_none());
}

#[test]
fn an_empty_firmware_file_is_none() {
    let f = Fake::new("empty");
    f.file("usr/lib/firmware/xone_dongle_02fe.bin", "");
    f.receiver("ruxone");
    assert!(f.preview(Driver::Ruxone).needs_terms);
    let file = f.root.join("usr/lib/firmware/xone_dongle_02fe.bin");
    f.install(&f.order(Driver::Ruxone));
    assert_eq!(fs::read_to_string(file).unwrap(), "x");
}

#[test]
fn firmware_needs_a_yes_and_a_network() {
    let mut f = Fake::new("firmware");
    f.add("ruxone-us");
    f.no_network = true;
    let job = f.job(&|_, _| {});
    assert_eq!(job.finish(Driver::RuxoneUs, false), Ok(Phase::TermsNeeded));
    assert_eq!(job.finish(Driver::RuxoneUs, true), Err(Reason::Firmware));
    let mut order = f.order(Driver::RuxoneUs);
    order.terms = false;
    assert_eq!(
        f.install(&order).reason,
        Some(Reason::Changed),
        "it was asked"
    );
}

#[test]
fn removing_leaves_the_rest() {
    let f = Fake::new("remove");
    f.install(&f.order(Driver::RuxoneUs));
    assert!(f.has(MODPROBE_FILE));
    f.add("ruxone-firmware");
    let end = f.job(&|_, _| {}).remove(Driver::RuxoneUs);
    assert_eq!(end.phase, Phase::Removed);
    assert_eq!(f.installs(), ["ruxone-firmware"], "the files are its own");
    assert!(!f.has(MODPROBE_FILE) && f.ran("--disable-repo=* --cacheonly do --action=remove"));
    assert!(f.has(REPOSITORY_FILE) && f.has("usr/lib/firmware/xone_dongle_02fe.bin"));
    // Not there: nothing to do.
    assert_eq!(
        f.job(&|_, _| {}).remove(Driver::Ruxone).phase,
        Phase::Removed
    );
    let mut f = Fake::new("remove-fails");
    f.add("ruxone-us");
    f.change_fails = true;
    let end = f.job(&|_, _| {}).remove(Driver::RuxoneUs);
    assert_eq!(end.phase, Phase::RemoveFailed);
}

#[test]
fn an_interrupted_job_is_told_and_an_old_end_is_not() {
    let f = Fake::new("store");
    let store = Store::new(&f.root);
    assert_eq!(store.last().phase, Phase::Idle);
    f.file("proc/sys/kernel/random/boot_id", "one\n");
    let progress = |phase| Progress {
        phase,
        driver: Some(Driver::Ruxone),
        reason: None,
    };
    store.set(&progress(Phase::Installing));
    assert_eq!(store.last().reason, Some(Reason::Interrupted));
    store.set(&progress(Phase::Removing));
    assert_eq!(store.last().phase, Phase::RemoveFailed);
    store.set(&progress(Phase::Restart));
    assert_eq!(store.last(), progress(Phase::Restart));
    f.file("proc/sys/kernel/random/boot_id", "two\n");
    assert_eq!(store.last().phase, Phase::Idle);
    store.set(&progress(Phase::RestartToUpdate));
    f.file("proc/sys/kernel/random/boot_id", "three\n");
    assert_eq!(store.last().phase, Phase::Idle);
    store.keep_order(&f.order(Driver::Ruxone)).unwrap();
    assert_eq!(store.last().phase, Phase::Continuing);
    f.file("var/lib/ruxone-setup/progress", "rubbish");
    assert_eq!(store.last().phase, Phase::Idle);
}

#[test]
fn names_come_out_of_a_plan() {
    let text = "{\"version\":\"1.0\",\"rpms\":[{\"nevra\":\"perl-IO-Socket-1:2.0-1.fc45.x86_64\",\"action\":\"Install\",\"reason\":\"Dependency\",\"repo_id\":\"updates\",\"package_path\":\"x\"}]}";
    let plan = parse_plan(text).unwrap();
    assert_eq!(plan[0].name, "perl-IO-Socket");
    assert!(parse_plan("{\"rpms\":[{}]}").is_err());
    assert!(parse_plan("").is_err());
    assert!(parse_plan("{}").unwrap().is_empty());
}
