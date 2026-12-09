use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone)]
struct Gpu {
    address: String,
    vendor: String,
    device: String,
    vendor_name: String,
    device_name: String,
    driver: Option<String>,
    driver_path: Option<String>,
}

fn read_trim(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn hex_id(s: &str) -> String {
    s.strip_prefix("0x").unwrap_or(s).to_ascii_lowercase()
}

fn vendor_name(id: &str) -> &'static str {
    match hex_id(id).as_str() {
        "10de" => "NVIDIA",
        "1002" | "1022" => "AMD",
        "8086" => "Intel",
        _ => "Unknown",
    }
}

fn device_label(vendor: &str, device: &str) -> String {
    // A complete human-readable PCI database is intentionally not bundled.
    // The vendor/device IDs remain available for exact identification.
    format!("PCI device {}:{}", vendor, device)
}

fn discover_gpus() -> Vec<Gpu> {
    let mut found = Vec::new();
    let base = Path::new("/sys/bus/pci/devices");
    let entries = match fs::read_dir(base) {
        Ok(v) => v,
        Err(_) => return found,
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let class = read_trim(&path.join("class")).unwrap_or_default();
        // PCI display controller class: 0x03xxxx (VGA, 3D, display).
        if !class.starts_with("0x03") {
            continue;
        }

        let vendor = read_trim(&path.join("vendor")).unwrap_or_else(|| "unknown".into());
        let device = read_trim(&path.join("device")).unwrap_or_else(|| "unknown".into());
        let driver_link = path.join("driver");
        let driver_path = fs::read_link(&driver_link).ok()
            .map(|p| p.to_string_lossy().into_owned());
        let driver = driver_path.as_ref()
            .and_then(|p| Path::new(p).file_name())
            .map(|s| s.to_string_lossy().into_owned());

        let address = entry.file_name().to_string_lossy().into_owned();
        let vname = vendor_name(&vendor).to_string();
        let dname = device_label(&vendor, &device);

        found.push(Gpu {
            address, vendor, device, vendor_name: vname,
            device_name: dname, driver, driver_path
        });
    }
    found.sort_by(|a, b| a.address.cmp(&b.address));
    found
}

fn print_gpu(g: &Gpu) {
    println!("GPU: {} ({})", g.vendor_name, g.device_name);
    println!("  PCI address : {}", g.address);
    println!("  Vendor ID   : {}", g.vendor);
    println!("  Device ID   : {}", g.device);
    match &g.driver {
        Some(d) => println!("  Driver      : {} [bound]", d),
        None => println!("  Driver      : none [not bound]"),
    }
    println!();
}

fn read_kernel_log() -> String {
    // dmesg may be restricted. This is best-effort and never changes the system.
    Command::new("dmesg").arg("--color=never").output().ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

fn gpu_log_lines(log: &str) -> Vec<String> {
    let needles = [
        "drm", "amdgpu", "i915", "xe ", "nouveau", "nvidia",
        "firmware", "gpu", "ring timeout", "fallen off the bus",
    ];
    log.lines()
        .filter(|line| {
            let lower = line.to_ascii_lowercase();
            needles.iter().any(|n| lower.contains(n))
        })
        .rev()
        .take(30)
        .map(|s| s.to_string())
        .collect()
}

fn scan() -> Vec<Gpu> {
    println!("Linux Brain — GPU Scan\n");
    let gpus = discover_gpus();
    if gpus.is_empty() {
        println!("[WARN] No PCI display controller found in /sys/bus/pci/devices.");
        println!("This may be a VM, non-PCI graphics device, restricted environment, or missing sysfs access.");
    } else {
        for g in &gpus { print_gpu(g); }
    }
    println!("Detected {} display controller(s).", gpus.len());
    gpus
}

fn diagnose() {
    let gpus = scan();
    println!("\nDiagnosis");
    if gpus.is_empty() {
        println!("[WARN] Hardware discovery was inconclusive. No driver change is recommended.");
        return;
    }
    for g in &gpus {
        match &g.driver {
            Some(driver) => println!("[INFO] {} at {} is bound to driver '{}'. This confirms binding, not full functionality.",
                                     g.vendor_name, g.address, driver),
            None => println!("[WARN] {} at {} has no driver bound. Check kernel support, module availability, firmware, and boot logs.",
                             g.vendor_name, g.address),
        }
    }

    let lines = gpu_log_lines(&read_kernel_log());
    if lines.is_empty() {
        println!("[INFO] No readable GPU-related dmesg lines found. dmesg may require elevated permissions.");
    } else {
        println!("\nRecent GPU-related kernel messages (best effort):");
        for line in lines { println!("  {}", line); }
    }
    println!("\nNo files changed. No driver installed or downloaded.");
}

fn report() {
    let gpus = discover_gpus();
    let mut out = String::from("Linux Brain report\n==================\n");
    out.push_str(&format!("Kernel: {}\n", read_trim(Path::new("/proc/sys/kernel/osrelease")).unwrap_or_else(|| "unknown".into())));
    out.push_str(&format!("GPU count: {}\n\n", gpus.len()));
    for g in &gpus {
        out.push_str(&format!(
            "{} {} at {}\nVendor ID: {}\nDevice ID: {}\nDriver: {}\n\n",
            g.vendor_name, g.device_name, g.address, g.vendor, g.device,
            g.driver.clone().unwrap_or_else(|| "not bound".into())
        ));
    }
    let out_dir = PathBuf::from("linux-brain-report.txt");
    match fs::write(&out_dir, out) {
        Ok(_) => println!("Report written to {}", out_dir.display()),
        Err(e) => eprintln!("Could not write report: {}", e),
    }
}

fn drivers_find() {
    let path = Path::new("/usr/share/linux-brain/drivers_links.txt");
    let fallback = Path::new("data/drivers_links.txt");
    let selected = if path.exists() { path } else { fallback };
    println!("Curated driver and graphics-stack sources\n");
    match fs::read_to_string(selected) {
        Ok(contents) => print!("{}", contents),
        Err(_) => {
            println!("Driver source list not found.");
            println!("Expected: /usr/share/linux-brain/drivers_links.txt");
        }
    }
    println!("\nNote: links are starting points, not proof that a specific package is compatible.");
}

fn help() {
    println!("Linux Brain 0.1.0 — lightweight Linux GPU diagnostics");
    println!("\nUsage:");
    println!("  lb scan             Detect PCI graphics devices and bound drivers");
    println!("  lb diagnose         Run basic, read-only GPU diagnostics");
    println!("  lb drivers find     Show curated graphics-driver source links");
    println!("  lb report           Write linux-brain-report.txt");
    println!("  lb help             Show this help");
    println!("  lb version          Show version");
    println!("\nThis initial build does not install, remove, or modify drivers.");
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.as_slice() {
        [] => help(),
        [cmd] if cmd == "scan" => { scan(); },
        [cmd] if cmd == "diagnose" => diagnose(),
        [cmd] if cmd == "report" => report(),
        [a, b] if a == "drivers" && b == "find" => drivers_find(),
        [cmd] if cmd == "help" || cmd == "--help" || cmd == "-h" => help(),
        [cmd] if cmd == "version" || cmd == "--version" || cmd == "-V" => println!("Linux Brain 0.1.0"),
        _ => { eprintln!("Unknown command. Run 'lb help'."); std::process::exit(2); }
    }
}
