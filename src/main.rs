mod access;
mod app;
mod git;
mod model;
mod scan;
mod ssd;
mod treemap;

use model::human;
use scan::Tag;
use std::path::{Path, PathBuf};

const HELP: &str = "lapang [folder]            buka aplikasi
lapang --report [folder]   cetak ringkasan di terminal (tidak menghapus apa pun)
lapang --ssd               cetak kesehatan SSD
lapang --access            cek izin Full Disk Access
lapang --version           cetak versi";

fn main() -> eframe::Result {
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{HELP}");
        return Ok(());
    }
    if args.first().is_some_and(|a| a == "--ssd") {
        match ssd::drives() {
            Ok(drives) => drives.iter().for_each(|d| println!("{d:#?}")),
            Err(e) => eprintln!("{e}"),
        }
        return Ok(());
    }
    if args.first().is_some_and(|a| a == "--access") {
        for (path, result) in access::report() {
            println!("{}: {result}", path.display());
        }
        println!("full disk access: {}", access::has_full_disk_access());
        return Ok(());
    }
    if args.first().is_some_and(|a| a == "--version" || a == "-V") {
        println!("lapang {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let report_mode = args.first().is_some_and(|a| a == "--report");
    if report_mode {
        args.remove(0);
    }
    let path = args.into_iter().next().map(PathBuf::from);
    if report_mode {
        let path = path.unwrap_or_else(scan::home);
        if let Err(e) = report(&path) {
            eprintln!("{}: {e}", path.display());
            std::process::exit(1);
        }
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1200.0, 780.0])
            .with_min_inner_size([900.0, 560.0])
            .with_maximized(true),
        multisampling: 4,
        ..Default::default()
    };
    eframe::run_native(
        "Lapang",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(path, &cc.egui_ctx)))),
    )
}

fn report(path: &Path) -> std::io::Result<()> {
    let path = path.canonicalize()?;
    let progress = scan::Progress::default();
    let start = std::time::Instant::now();
    let tree = scan::scan(&path, &progress)?;
    println!(
        "{}: {} dalam {} file, {:.1} dtk, {} tidak terbaca",
        path.display(),
        human(tree.size),
        tree.files,
        start.elapsed().as_secs_f32(),
        progress.errors.load(std::sync::atomic::Ordering::Relaxed),
    );
    println!("\nTerbesar:");
    for child in tree.children.iter().take(15) {
        println!("{:>9}  {}", human(child.size), child.name);
    }
    println!("\nKandidat bersih (30 terbesar):");
    for id in model::candidates(&tree).iter().take(30) {
        let node = model::get(&tree, id);
        let full = model::path_of(&tree, &path, id);
        let note = match node.tag {
            Tag::Safe(what) => format!("AMAN      {what}"),
            Tag::Check(what) => format!("CEK       {what}"),
            Tag::Worktree => {
                let s = git::check(&full);
                if s.safe() {
                    "AMAN      worktree bersih, merged, pushed".into()
                } else {
                    format!("CEK       worktree: {}", s.problems.join("; "))
                }
            }
            Tag::None => continue,
        };
        println!(
            "{:>9}  {note}\n           {}",
            human(node.size),
            full.display()
        );
    }
    Ok(())
}
