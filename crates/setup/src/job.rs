// SPDX-License-Identifier: GPL-2.0-or-later
//! The work itself: from "nothing there" or another driver to one driver
//! that runs. There is no way back in the middle (RPM has none), so every
//! step can run again, and "Try again" starts from the top.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use ruxone_client::installer::{Phase, Preview, Progress, Reason};
use ruxone_client::setup::{Driver, Facts, RECEIVERS, WIFI_TAKES};

use crate::machine::{Machine, write};
use crate::store::{FOLDER, Order, Store};

const DNF: &str = "/usr/bin/dnf";
const RPM: &str = "/usr/bin/rpm";
const SYSTEMCTL: &str = "/usr/bin/systemctl";
const MODPROBE: &str = "/usr/sbin/modprobe";
/// Not `modprobe -r`: that needs the file, which left with the package.
const RMMOD: &str = "/usr/sbin/rmmod";
const DKMS: &str = "/usr/sbin/dkms";
const SERVICE_SETUP: &str = "/usr/lib/ruxone-us/service-setup";
const RESUME_UNIT: &str = "ruxone-setup-resume.service";
/// systemd's mark that the next start installs updates, whoever prepared them.
const UPDATE_MARK: &str = "system-update";
/// dnf's note about updates that it stored. It outlives a failure.
const UPDATE_STATE: &str = "usr/lib/sysimage/libdnf5/offline/offline-transaction-state.toml";

/// Our packages come only from here.
const REPOSITORY: &str = "copr:copr.fedorainfracloud.org:vectorwpl:ruxone";
const REPOSITORY_FILE: &str =
    "etc/yum.repos.d/_copr:copr.fedorainfracloud.org:vectorwpl:ruxone.repo";
const REPOSITORY_ADDRESS: &str =
    "https://download.copr.fedorainfracloud.org/results/vectorwpl/ruxone/";
/// COPR's key for it, so that none is fetched at the first use.
const KEY_FILE: &str = "/usr/share/ruxone-setup/copr.gpg";

/// The helper's own, so that it never touches a file of somebody else.
const MODPROBE_FILE: &str = "etc/modprobe.d/ruxone-setup.conf";
const MODPROBE_TEXT: &str = "\
# Written by ruxone-setup: Linux's Wi-Fi driver takes the Xbox Wireless Adapter
# before ruxone-us can. Installing another driver with the desktop app removes
# this file.
blacklist mt76x2u
";

/// Every package of ours that can stand in the way of another one.
const OURS: [&str; 5] = [
    "ruxone-us",
    "ruxoned",
    "ruxone-dkms",
    "ruxone-c-dkms",
    // From a release: it needs exactly one version of the services.
    "ruxone-firmware",
];
/// kB that the packages, the compiler and the build need.
const SPACE_MODULE: u64 = 2_000_000;
const SPACE_SERVICE: u64 = 500_000;

type Failure = Reason;

fn packages(driver: Driver) -> &'static [&'static str] {
    match driver {
        Driver::Ruxone => &["ruxone-dkms", "ruxoned"],
        Driver::RuxoneC => &["ruxone-c-dkms", "ruxoned"],
        Driver::RuxoneUs => &["ruxone-us"],
    }
}

fn module(driver: Driver) -> Option<&'static str> {
    match driver {
        Driver::Ruxone => Some("ruxone"),
        Driver::RuxoneC => Some("ruxone_c"),
        Driver::RuxoneUs => None,
    }
}

/// A package of another driver for the receiver.
fn is_rival(name: &str) -> bool {
    let driver = ["xone", "xonedo", "akmod-xone", "kmod-xone", "xow"]
        .iter()
        .any(|d| name == *d || name.strip_prefix(d).is_some_and(|r| r.starts_with('-')));
    // Its file serves our drivers as well.
    driver && !name.contains("firmware")
}

pub struct Job<'a> {
    pub machine: &'a dyn Machine,
    pub tell: &'a dyn Fn(Driver, Phase),
}

impl Job<'_> {
    fn path(&self, path: &str) -> PathBuf {
        self.machine.root().join(path)
    }

    fn facts(&self) -> Facts {
        Facts::read(self.machine.root())
    }

    fn installed(&self) -> Vec<String> {
        let all = self.machine.run(RPM, &["-qa", "--qf", "%{NAME}\\n"]);
        all.text.lines().map(str::to_owned).collect()
    }

    /// What stands in the way of `driver`.
    fn removes(&self, driver: Driver) -> Vec<String> {
        let mut found: Vec<String> = self
            .installed()
            .into_iter()
            .filter(|p| {
                (OURS.contains(&p.as_str()) && !packages(driver).contains(&p.as_str()))
                    || is_rival(p)
            })
            .collect();
        found.sort();
        found.dedup();
        found
    }

    /// The firmware files that are missing: for the receivers plugged in, or
    /// for all when there is none.
    fn missing_firmware(&self, facts: &Facts) -> Vec<String> {
        let plugged: Vec<String> = facts.receivers.iter().map(|r| r.product.clone()).collect();
        let mut wanted = if plugged.is_empty() {
            RECEIVERS.map(str::to_owned).to_vec()
        } else {
            plugged
        };
        wanted.sort();
        wanted.dedup();
        wanted.retain(|p| {
            let file = self.path(&firmware_file(p));
            !fs::metadata(file).is_ok_and(|m| m.len() > 0)
        });
        wanted
    }

    /// A device that is no receiver of ours uses `mt76x2u`.
    fn wifi_in_use(&self) -> bool {
        let entries = fs::read_dir(self.path("sys/bus/usb/drivers/mt76x2u"));
        entries.into_iter().flatten().flatten().any(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            // An interface, as 1-2:1.0; its device is 1-2.
            let Some((device, _)) = name.split_once(':') else {
                return false;
            };
            let id = |file: &str| {
                let path = self.path("sys/bus/usb/devices").join(device).join(file);
                fs::read_to_string(path)
                    .unwrap_or_default()
                    .trim()
                    .to_owned()
            };
            id("idVendor") != "045e" || !RECEIVERS.contains(&id("idProduct").as_str())
        })
    }

    /// Something of a driver that no package owns.
    fn is_from_source(&self) -> bool {
        let mut found: Vec<String> = ["usr/bin/ruxone-usd", "usr/bin/ruxoned"]
            .iter()
            .filter(|p| self.path(p).exists())
            .map(|p| format!("/{p}"))
            .collect();
        let sources = fs::read_dir(self.path("usr/src"));
        for entry in sources.into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let ours = ["ruxone-", "xone-", "xonedo-"]
                .iter()
                .any(|p| name.starts_with(p));
            if ours && entry.path().join("dkms.conf").exists() {
                found.push(format!("/usr/src/{name}"));
            }
        }
        found
            .iter()
            .any(|path| !self.machine.run(RPM, &["-qf", path]).ok)
    }

    /// Our package source as it is set up, if it is. An error when it is
    /// switched off or somebody changed where it leads or how it is checked.
    /// dnf is told the address and the checks once more ([`Job::dnf`]).
    fn repository(&self) -> Result<bool, Failure> {
        let mut found = false;
        // The second folder changes single lines of the first.
        let folders = ["etc/yum.repos.d", "etc/dnf/repos.override.d"];
        let files = folders.map(|f| fs::read_dir(self.path(f)));
        for file in files.into_iter().flatten().flatten().flatten() {
            let whole = file.path().parent() == Some(&self.path(folders[0]));
            if file.path().extension().is_none_or(|e| e != "repo") {
                continue;
            }
            let text = fs::read_to_string(file.path()).unwrap_or_default();
            let mut ours = false;
            let mut here = false;
            let (mut address, mut key, mut checked) = (false, false, false);
            for line in text.lines() {
                // It goes on with the line above.
                if ours && line.starts_with([' ', '\t']) && !line.trim().is_empty() {
                    return Err(Reason::RepositoryChanged);
                }
                let line = line.trim();
                if let Some(section) = line.strip_prefix('[') {
                    ours = section.strip_suffix(']') == Some(REPOSITORY);
                    here |= ours;
                    continue;
                }
                let Some((name, value)) = line.split_once('=').filter(|_| ours) else {
                    continue;
                };
                let value = value.trim();
                let good = match name.trim() {
                    "baseurl" => {
                        address = value == repository_address();
                        address
                    }
                    "gpgkey" => {
                        key = value == format!("file://{KEY_FILE}")
                            || value == format!("{REPOSITORY_ADDRESS}pubkey.gpg");
                        key
                    }
                    "gpgcheck" => {
                        checked = value == "1";
                        checked
                    }
                    "enabled" => value == "1",
                    "mirrorlist" | "metalink" | "sslverify" | "proxy" | "includepkgs"
                    | "excludepkgs" | "exclude" => false,
                    _ => true,
                };
                if !good {
                    return Err(Reason::RepositoryChanged);
                }
            }
            if here && whole && !(address && key && checked) {
                return Err(Reason::RepositoryChanged);
            }
            found |= here && whole;
        }
        Ok(found)
    }

    fn add_repository(&self) -> Result<(), Failure> {
        if self.repository()? {
            return Ok(());
        }
        let text = format!(
            "[{REPOSITORY}]\nname=Copr repo for ruxone owned by vectorwpl\n\
             baseurl={}\ntype=rpm-md\n\
             skip_if_unavailable=True\ngpgcheck=1\ngpgkey=file://{KEY_FILE}\n\
             repo_gpgcheck=0\nenabled=1\nenabled_metadata=1\n",
            repository_address()
        );
        write(&self.path(REPOSITORY_FILE), &text).map_err(internal)
    }

    /// What `install` would do. Changes nothing.
    pub fn preview(&self, driver: Driver) -> Preview {
        let facts = self.facts();
        let removes = self.removes(driver);
        // Its removal takes the files along.
        let firmware_goes = removes.iter().any(|p| p == "ruxone-firmware");
        let refused = facts.refuses(driver).or_else(|| {
            if self.is_from_source() {
                Some(Reason::FromSource)
            } else {
                self.repository().err()
            }
        });
        Preview {
            needs_terms: firmware_goes || !self.missing_firmware(&facts).is_empty(),
            // ruxone-us may also come in place of a module that is not built.
            wifi_in_use: self.wifi_in_use(),
            removes,
            refused,
        }
    }

    pub fn install(&self, order: &Order, resumed: bool) -> Progress {
        let mut driver = order.driver;
        (self.tell)(driver, Phase::Checking);
        let result = self.try_install(order, resumed).or_else(|reason| {
            if reason != Reason::Build || (self.wifi_in_use() && !order.wifi) {
                return Err(reason);
            }
            // The summary said so.
            driver = Driver::RuxoneUs;
            (self.tell)(driver, Phase::Fallback);
            let instead = Order {
                driver,
                removes: self.removes(driver),
                ..order.clone()
            };
            self.try_install(&instead, resumed)
        });
        end(driver, result)
    }

    fn try_install(&self, order: &Order, resumed: bool) -> Result<Phase, Failure> {
        let driver = order.driver;
        let tell = |phase| (self.tell)(driver, phase);
        let seen = self.preview(driver);
        if let Some(reason) = seen.refused {
            return Err(reason);
        }
        if seen.removes != order.removes {
            return Err(Reason::Changed);
        }
        if driver == Driver::RuxoneUs && seen.wifi_in_use && !order.wifi {
            return Err(Reason::Wifi);
        }
        if seen.needs_terms && !order.terms {
            return Err(Reason::Changed);
        }
        self.space(module(driver).map_or(SPACE_SERVICE, |_| SPACE_MODULE))?;
        self.add_repository()?;

        tell(Phase::Downloading);
        let mut change = Vec::new();
        if self.repair(driver)? {
            let end = if module(driver).is_some() && !resumed {
                Some(self.update_first(order)?)
            } else {
                None
            };
            let store = Store::new(self.machine.root());
            store.note_packages(&[]).map_err(internal)?;
            if let Some(end) = end {
                return Ok(end);
            }
        }
        let removes: Vec<&str> = order.removes.iter().map(String::as_str).collect();
        if !removes.is_empty() {
            change.push("--action=remove");
            change.extend(&removes);
        }
        let from = format!("--from-repo={REPOSITORY}");
        change.extend(["--action=install", &from]);
        change.extend(packages(driver));
        let plan = self.plan(&change)?;
        check_plan(&plan, &removes)?;
        if plan
            .iter()
            .any(|p| p.name == "kernel-core" && p.action == "Install")
        {
            // A new kernel on a system that is not up to date may not start.
            if resumed {
                return Err(Reason::Transaction);
            }
            return self.update_first(order);
        }

        tell(Phase::Installing);
        self.change(&change, &plan, packages(driver))?;
        let _ = self.machine.run(DNF, &["-y", "clean", "packages"]);
        if let Some(module) = module(driver) {
            self.built(driver, module)?;
        }
        self.finish(driver, order.terms)
    }

    fn space(&self, needed: u64) -> Result<(), Failure> {
        let free = self
            .machine
            .run("/usr/bin/df", &["-k", "--output=avail", "/usr", "/var"]);
        let least = free
            .text
            .lines()
            .filter_map(|l| l.trim().parse::<u64>().ok());
        match least.min() {
            Some(free) if free < needed => Err(Reason::Space),
            _ => Ok(()),
        }
    }

    /// Run `dnf do` through `before`, a program with its arguments.
    fn dnf(&self, before: &[&str], options: &[&str], change: &[&str]) -> bool {
        let set = format!("--setopt={REPOSITORY}");
        let ours = [
            format!("{set}.baseurl={}", repository_address()),
            format!("{set}.gpgkey=file://{KEY_FILE}"),
            format!("{set}.gpgcheck=1"),
            format!("{set}.enabled=1"),
            format!("{set}.skip_if_unavailable=0"),
        ];
        let mut args = before[1..].to_vec();
        args.push(DNF);
        args.extend(DNF_ALWAYS);
        if installs(change) {
            args.extend(ours.iter().map(String::as_str));
        } else {
            // Nor the network.
            args.push("--disable-repo=*");
        }
        // dnf takes the others only as options of `do`.
        let (early, late): (Vec<&str>, Vec<&str>) =
            options.iter().partition(|o| **o == "--cacheonly");
        args.extend(early);
        args.push("do");
        args.extend(change);
        args.extend(late);
        self.machine.run(before[0], &args).ok
    }

    /// Download what a change needs, then resolve it from what is here now,
    /// as [`Job::change`] does it. Changes nothing.
    fn plan(&self, change: &[&str]) -> Result<Vec<Planned>, Failure> {
        // A download that hangs ends, a change that runs never does.
        let limit = ["/usr/bin/timeout", "--kill-after=30", "3600"];
        if installs(change) && !self.dnf(&limit, &["--downloadonly"], change) {
            return Err(Reason::PackageManager);
        }
        let folder = format!("/{FOLDER}/plan");
        let _ = fs::remove_dir_all(self.path(&folder[1..]));
        let store = format!("--store={folder}");
        let ok = self.dnf(&limit, &["--cacheonly", &store], change);
        let text = fs::read_to_string(self.path(&folder[1..]).join("transaction.json"));
        let _ = fs::remove_dir_all(self.path(&folder[1..]));
        if !ok {
            return Err(Reason::PackageManager);
        }
        // Without a file there is nothing to do.
        text.map_or(Ok(Vec::new()), |t| parse_plan(&t))
    }

    /// The same change again, now for real: from the same metadata and
    /// packages, without the network, and with the signatures checked, which
    /// a stored plan would not do.
    fn change(&self, change: &[&str], plan: &[Planned], wanted: &[&str]) -> Result<(), Failure> {
        // After a power cut the package database can name packages whose files
        // never reached the disk, so what comes is noted before.
        let store = Store::new(self.machine.root());
        let before = store.unsafe_packages();
        let mut comes = before.clone();
        comes.extend(plan.iter().filter(|p| p.comes()).map(|p| p.nevra.clone()));
        store.note_packages(&comes).map_err(internal)?;
        let inhibit = [
            "/usr/bin/systemd-inhibit",
            "--what=shutdown:sleep",
            "--mode=block",
            "--who=ruxone-setup",
            "--why=A driver is being installed",
        ];
        // It would make our updates invalid, and nobody waits for them now.
        self.forget_order();
        let ok = self.dnf(&inhibit, &["--cacheonly"], change);
        let mut query = vec!["-q"];
        query.extend(wanted);
        if ok && (wanted.is_empty() || self.machine.run(RPM, &query).ok) {
            self.sync();
            store.note_packages(&before).map_err(internal)
        } else {
            Err(Reason::Transaction)
        }
    }

    fn sync(&self) {
        let _ = self.machine.run("/usr/bin/sync", &[]);
    }

    /// Install the packages of a change that was cut off once more, as their
    /// files may be damaged though they count as installed. True: the headers
    /// of this kernel are damaged and no longer offered, so only an update of
    /// the system helps; they stay noted.
    fn repair(&self, driver: Driver) -> Result<bool, Failure> {
        let store = Store::new(self.machine.root());
        let noted = store.unsafe_packages();
        if noted.is_empty() {
            return Ok(false);
        }
        let all = self.machine.run(RPM, &["-qa", "--qf", "%{NEVRA}\\n"]);
        if !all.ok {
            return Err(Reason::PackageManager);
        }
        let mut damaged: Vec<&str> = all.text.lines().map(str::trim).collect();
        damaged.retain(|p| noted.iter().any(|n| *n == p.replace("-0:", "-")));
        if !damaged.is_empty() {
            (self.tell)(driver, Phase::Repairing);
            let from = format!("--from-repo={REPOSITORY}");
            let (ours, others): (Vec<&str>, Vec<&str>) = damaged
                .iter()
                .partition(|p| name_of(p).is_some_and(|n| OURS.contains(&n)));
            let mut change = vec!["--skip-unavailable"];
            if !others.is_empty() {
                change.push("--action=reinstall");
                change.extend(&others);
            }
            if !ours.is_empty() {
                change.extend(["--action=reinstall", &from]);
                change.extend(&ours);
            }
            let plan = self.plan(&change)?;
            check_plan(&plan, &[])?;
            if !plan.is_empty() {
                self.change(&change, &plan, &[])?;
            }
            let done = |p: &&str| {
                plan.iter()
                    .any(|q| q.comes() && Some(&*q.name) == name_of(p))
            };
            damaged.retain(|p| !done(p));
        }
        // Where the source has only a newer version, that one. What cannot be
        // repaired must not stop every installation from now on: whether the
        // module can be built shows soon enough.
        let (kernel, others): (Vec<&str>, Vec<&str>) =
            damaged.iter().partition(|p| p.starts_with("kernel-"));
        if !others.is_empty() && !self.renew(&others) {
            eprintln!("ruxone-setup: not repaired: {}", others.join(" "));
        }
        let mut headers: Vec<String> = kernel.iter().map(|p| (*p).to_owned()).collect();
        headers.retain(|p| p.starts_with("kernel-devel-"));
        if !headers.is_empty() {
            eprintln!("ruxone-setup: damaged: {}", headers.join(" "));
        }
        store.note_packages(&headers).map_err(internal)?;
        Ok(!headers.is_empty())
    }

    /// Upgrade these packages, without a new kernel ([`Job::update_first`]).
    fn renew(&self, packages: &[&str]) -> bool {
        let mut change = vec!["--skip-unavailable", "--action=upgrade"];
        change.extend(packages.iter().filter_map(|p| name_of(p)));
        let Ok(plan) = self.plan(&change) else {
            return false;
        };
        let comes = |name: &str| plan.iter().any(|p| p.comes() && p.name == name);
        let all = packages.iter().filter_map(|p| name_of(p)).all(comes);
        check_plan(&plan, &[]).is_ok()
            && !comes("kernel-core")
            && (plan.is_empty() || self.change(&change, &plan, &[]).is_ok())
            && all
    }

    /// Have all updates installed by the next start, whoever restarts the
    /// computer, and go on after it.
    fn update_first(&self, order: &Order) -> Result<Phase, Failure> {
        let store = Store::new(self.machine.root());
        let armed = self.path(UPDATE_MARK).is_symlink() || self.path(UPDATE_MARK).exists();
        if store.order().is_some() {
            if armed {
                // Ours: they are ready already.
                store.keep_order(order).map_err(internal)?;
                return Ok(Phase::RestartToUpdate);
            }
        } else {
            let state = fs::read_to_string(self.path(UPDATE_STATE)).unwrap_or_default();
            let stored = state
                .lines()
                .filter_map(|l| l.split_once('='))
                .any(|(k, v)| k.trim() == "status" && v.trim() == "\"download-complete\"");
            if armed || stored {
                // Somebody else's.
                return Err(Reason::UpdatesWait);
            }
        }
        // What a failure left behind.
        self.drop_updates();
        // First, so that a helper that is cut off knows them as its own.
        store.keep_order(order).map_err(internal)?;
        (self.tell)(order.driver, Phase::DownloadingUpdate);
        let args = ["--kill-after=30", "7200", DNF, "-y", "upgrade", "--offline"];
        if !self.machine.run("/usr/bin/timeout", &args).ok {
            self.forget_order();
            return Err(Reason::PackageManager);
        }
        // dnf's own switch: be ready for the restart, but do not restart.
        let ready = [
            "DNF_SYSTEM_UPGRADE_NO_REBOOT=1",
            DNF,
            "-y",
            "offline",
            "reboot",
        ];
        if self.machine.run(SYSTEMCTL, &["enable", RESUME_UNIT]).ok
            && self.machine.run("/usr/bin/env", &ready).ok
        {
            return Ok(Phase::RestartToUpdate);
        }
        self.forget_order();
        Err(Reason::Internal)
    }

    fn drop_updates(&self) {
        let _ = self.machine.run(DNF, &["-y", "offline", "clean"]);
    }

    /// Nothing is left to go on with after a restart, and the updates that
    /// we prepared for it go, also when they failed.
    pub fn forget_order(&self) {
        let store = Store::new(self.machine.root());
        if store.order().is_some() {
            self.drop_updates();
            store.drop_order();
            let _ = self.machine.run(SYSTEMCTL, &["disable", RESUME_UNIT]);
        }
    }

    /// The kernel that starts next.
    fn next_kernel(&self) -> String {
        let default = self.machine.run("/usr/sbin/grubby", &["--default-kernel"]);
        default
            .text
            .trim()
            .strip_prefix("/boot/vmlinuz-")
            .filter(|k| default.ok && !k.contains('/'))
            .map_or_else(|| self.facts().kernel().to_owned(), str::to_owned)
    }

    fn has_module(&self, module: &str, kernel: &str) -> bool {
        let args = ["-k", kernel, "-F", "name", module];
        self.machine.run("/usr/sbin/modinfo", &args).ok
    }

    fn built(&self, driver: Driver, module: &str) -> Result<(), Failure> {
        let kernel = self.next_kernel();
        if self.has_module(module, &kernel) {
            return Ok(());
        }
        // The package builds it in its last step, which an interrupted
        // installation left out; dkms may not even know of it.
        let package = packages(driver)[0];
        let version = self
            .machine
            .run(RPM, &["-q", "--qf", "%{VERSION}", package]);
        let source = format!("{}/{}", driver.name(), version.text.trim());
        let _ = self.machine.run(DKMS, &["add", &source]);
        let install = ["install", &source, "-k", &kernel, "--force"];
        let _ = self.machine.run(DKMS, &install);
        if self.has_module(module, &kernel) {
            self.sync();
            Ok(())
        } else {
            Err(Reason::Build)
        }
    }

    /// The packages are there: firmware, the Wi-Fi driver, the start.
    fn finish(&self, driver: Driver, terms: bool) -> Result<Phase, Failure> {
        let facts = self.facts();
        let own_file = self.path(MODPROBE_FILE);
        let wifi_takes = |r: &str| WIFI_TAKES.contains(&r);
        let blacklist = driver == Driver::RuxoneUs
            && (facts.receivers.is_empty()
                || facts.receivers.iter().any(|r| wifi_takes(&r.product)));
        if blacklist {
            write(&own_file, MODPROBE_TEXT).map_err(internal)?;
        } else {
            let _ = fs::remove_file(&own_file);
        }

        // First, so that the driver finds it when it starts.
        let missing = self.missing_firmware(&facts);
        if !missing.is_empty() {
            if !terms {
                self.start(driver, blacklist);
                return Ok(Phase::TermsNeeded);
            }
            (self.tell)(driver, Phase::Firmware);
            for product in &missing {
                // The service never replaces a file, not even an empty one.
                let file = self.path(&firmware_file(product));
                if fs::symlink_metadata(&file).is_ok_and(|m| m.is_file() && m.len() == 0) {
                    let _ = fs::remove_file(&file);
                }
            }
            let args = ["start", "ruxone-firmware.socket"];
            let _ = self.machine.run(SYSTEMCTL, &["daemon-reload"]);
            let _ = self.machine.run(SYSTEMCTL, &args);
            let failed = missing.iter().filter(|p| !self.machine.firmware(p)).count();
            if failed > 0 {
                self.start(driver, blacklist);
                return Err(Reason::Firmware);
            }
        }
        (self.tell)(driver, Phase::Starting);
        self.start(driver, blacklist);
        self.result(driver)
    }

    fn loaded(&self, module: &str) -> bool {
        self.path("sys/module").join(module).exists()
    }

    fn start(&self, driver: Driver, blacklist: bool) {
        let own = module(driver);
        for other in ["ruxone", "ruxone_c", "xone_dongle"] {
            if Some(other) != own && self.loaded(other) {
                let _ = self.machine.run(RMMOD, &[other]);
            }
        }
        // It may have the receiver.
        if (blacklist || own.is_some()) && self.loaded("mt76x2u") && !self.wifi_in_use() {
            let _ = self.machine.run(MODPROBE, &["-r", "mt76x2u"]);
        }
        let running = self.facts().kernel().to_owned();
        let service = if let Some(module) = own {
            if self.has_module(module, &running) {
                let _ = self.machine.run(MODPROBE, &[module]);
            }
            "ruxoned"
        } else {
            "ruxone-us"
        };
        let _ = self.machine.run(SERVICE_SETUP, &["install", service]);
    }

    fn receiver_ready(&self, driver: Driver) -> bool {
        let facts = self.facts();
        let Some(module) = module(driver) else {
            return facts.has_adapter(driver);
        };
        let class = fs::read_dir(self.path("sys/class").join(module));
        class
            .into_iter()
            .flatten()
            .flatten()
            .any(|d| fs::read_to_string(d.path().join("state")).is_ok_and(|s| s.trim() == "ready"))
    }

    /// What is left for the person to do.
    fn result(&self, driver: Driver) -> Result<Phase, Failure> {
        let facts = self.facts();
        let others = ["ruxone", "ruxone_c", "xone_dongle"];
        let own = module(driver);
        if others.iter().any(|o| Some(*o) != own && self.loaded(o)) {
            return Ok(Phase::Restart);
        }
        if let Some(module) = own.filter(|m| !self.loaded(m)) {
            // Built for the kernel that runs, so another start changes nothing.
            return if self.has_module(module, facts.kernel()) {
                Err(Reason::Load)
            } else {
                Ok(Phase::Restart)
            };
        }
        if facts.receivers.is_empty() {
            return Ok(Phase::PlugIn);
        }
        for _ in 0..20 {
            if self.receiver_ready(driver) {
                return Ok(Phase::Ready);
            }
            self.machine.wait(Duration::from_secs(1));
        }
        Ok(Phase::Replug)
    }

    /// What `remove` takes: the driver and its service. ruxone-firmware
    /// stays, as the firmware files would go with it.
    fn driver_packages(&self, driver: Driver) -> Vec<String> {
        let installed = self.installed();
        packages(driver)
            .iter()
            .filter(|p| installed.iter().any(|i| i == *p))
            .map(|p| (*p).to_owned())
            .collect()
    }

    pub fn remove(&self, driver: Driver) -> Progress {
        let end = end(driver, self.try_remove(driver));
        let failed = end.phase == Phase::Failed;
        Progress {
            phase: if failed {
                Phase::RemoveFailed
            } else {
                end.phase
            },
            ..end
        }
    }

    fn try_remove(&self, driver: Driver) -> Result<Phase, Failure> {
        (self.tell)(driver, Phase::Removing);
        if !self.facts().has_installer() {
            return Err(Reason::System);
        }
        if self.is_from_source() {
            return Err(Reason::FromSource);
        }
        if !Store::new(self.machine.root()).unsafe_packages().is_empty() {
            // Not what was asked for; the next installation does it.
            eprintln!("ruxone-setup: an installation was cut off, packages may be damaged");
        }
        let list = self.driver_packages(driver);
        let names: Vec<&str> = list.iter().map(String::as_str).collect();
        if !names.is_empty() {
            let mut change = vec!["--action=remove"];
            change.extend(&names);
            let plan = self.plan(&change)?;
            check_plan(&plan, &names)?;
            self.change(&change, &plan, &[])?;
        }
        let _ = fs::remove_file(self.path(MODPROBE_FILE));
        let Some(module) = module(driver).filter(|m| self.loaded(m)) else {
            return Ok(Phase::Removed);
        };
        let _ = self.machine.run(RMMOD, &[module]);
        Ok(if self.loaded(module) {
            Phase::Restart
        } else {
            Phase::Removed
        })
    }
}

/// `-y` answers the question about the change; what would be removed was
/// checked before. Unused packages stay: they are not ours to judge.
const DNF_ALWAYS: [&str; 3] = [
    "-y",
    "--setopt=clean_requirements_on_remove=0",
    "--setopt=keepcache=1",
];

fn firmware_file(product: &str) -> String {
    format!("usr/lib/firmware/xone_dongle_{product}.bin")
}

fn installs(change: &[&str]) -> bool {
    change
        .iter()
        .any(|a| a.starts_with("--action=") && *a != "--action=remove")
}

fn repository_address() -> String {
    format!("{REPOSITORY_ADDRESS}fedora-$releasever-$basearch/")
}

fn internal(e: std::io::Error) -> Failure {
    eprintln!("ruxone-setup: {e}");
    Reason::Internal
}

fn end(driver: Driver, result: Result<Phase, Failure>) -> Progress {
    let (phase, reason) = match result {
        Ok(phase) => (phase, None),
        Err(reason) => (Phase::Failed, Some(reason)),
    };
    Progress {
        phase,
        driver: Some(driver),
        reason,
    }
}

/// One package in a resolved change.
#[derive(Debug, Eq, PartialEq)]
struct Planned {
    /// Name, version and architecture, as RPM's `%{NEVRA}`.
    nevra: String,
    name: String,
    action: String,
    repository: String,
}

impl Planned {
    fn comes(&self) -> bool {
        matches!(self.action.as_str(), "Install" | "Upgrade" | "Reinstall")
    }
}

/// `name-version-release.arch`: the name.
fn name_of(nevra: &str) -> Option<&str> {
    let mut parts = nevra.rsplitn(3, '-');
    let (_, _) = (parts.next()?, parts.next()?);
    parts.next()
}

fn parse_plan(text: &str) -> Result<Vec<Planned>, Failure> {
    let read = || {
        let plan: serde_json::Value = serde_json::from_str(text).ok()?;
        let Some(rpms) = plan.get("rpms") else {
            return Some(Vec::new());
        };
        rpms.as_array()?
            .iter()
            .map(|rpm| {
                let word = |key: &str| Some(rpm.get(key)?.as_str()?.to_owned());
                Some(Planned {
                    nevra: word("nevra")?,
                    name: name_of(&word("nevra")?)?.to_owned(),
                    action: word("action")?,
                    repository: word("repo_id").unwrap_or_default(),
                })
            })
            .collect()
    };
    read().ok_or_else(|| {
        eprintln!("ruxone-setup: the plan of dnf cannot be read");
        Reason::Internal
    })
}

/// Only what was agreed to goes, and our packages come from our source.
fn check_plan(plan: &[Planned], removes: &[&str]) -> Result<(), Failure> {
    let comes = |name: &str| plan.iter().any(|p| p.name == name && p.comes());
    for p in plan {
        let good = match p.action.as_str() {
            // It stands for a yes to Microsoft's terms.
            "Install" | "Upgrade" | "Reinstall" if p.name == "ruxone-firmware" => false,
            "Install" | "Upgrade" | "Reinstall" => {
                !(OURS.contains(&p.name.as_str()))
                    || p.repository == REPOSITORY
                    || p.repository == format!("@stored_transaction({REPOSITORY})")
            }
            // The old version of an upgrade, or a package that another replaces.
            "Replaced" => comes(&p.name) || removes.contains(&p.name.as_str()),
            "Remove" => removes.contains(&p.name.as_str()),
            "Reason Change" => true,
            _ => false,
        };
        if !good {
            eprintln!("ruxone-setup: not agreed to: {} {}", p.action, p.name);
            return Err(Reason::Conflict);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "job_tests.rs"]
mod tests;
