#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod capture;
mod control;
mod cursor;
mod discovery;
mod firewall;
mod host;
mod net;
mod protocol;
mod settings;
mod theme;
mod update;
mod viewer;

use eframe::egui;
use std::sync::Arc;

const APP_NAME: &str = "AirCast";
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

fn print_help() {
    println!("{APP_NAME} {APP_VERSION}");
    println!("Partage d'écran PC à PC sur le réseau local (Windows et Linux).\n");
    println!("UTILISATION :");
    println!("  aircast-pc                 Lance l'interface graphique");
    println!("  aircast-pc --help          Affiche cette aide");
    println!("  aircast-pc --version       Affiche la version");
    println!("  aircast-pc --probe [png]   Teste la capture de l'écran principal et");
    println!("                             l'enregistre en PNG (défaut : probe.png)");
    println!("\nRÉSEAU :");
    println!(
        "  Protocole TCP, port par défaut {} ; découverte UDP sur le port {}.",
        protocol::DEFAULT_PORT,
        discovery::DISCOVERY_PORT
    );
    println!("\nDépôt : {REPOSITORY}");
    println!("Licence : MIT");
}

fn load_icon() -> Option<Arc<egui::IconData>> {
    let bytes = include_bytes!("../assets/icon.png");
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = image.dimensions();
    Some(Arc::new(egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    }))
}

fn run_probe(args: &[String]) -> i32 {
    let path = args
        .get(1)
        .filter(|value| !value.starts_with('-'))
        .cloned()
        .unwrap_or_else(|| "probe.png".to_string());
    match capture::list_monitors() {
        Ok(monitors) => {
            for monitor in &monitors {
                println!(
                    "- écran {} : {} ({}×{}){}",
                    monitor.id,
                    monitor.name,
                    monitor.width,
                    monitor.height,
                    if monitor.primary { " [principal]" } else { "" }
                );
            }
        }
        Err(error) => println!("Liste des écrans indisponible : {error}"),
    }
    match capture::probe_screenshot(&path) {
        Ok(info) => {
            println!("Capture enregistrée dans {path} ({info}).");
            0
        }
        Err(error) => {
            eprintln!("Échec de la capture : {error}");
            1
        }
    }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--help") | Some("-h") => {
            print_help();
            return Ok(());
        }
        Some("--version") | Some("-V") => {
            println!("{APP_NAME} {APP_VERSION}");
            return Ok(());
        }
        Some("--probe") => {
            std::process::exit(run_probe(&args));
        }
        Some(other) => {
            eprintln!("Option inconnue : {other}\n");
            print_help();
            std::process::exit(2);
        }
        None => {}
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_app_id("aircast-pc")
        .with_inner_size([960.0, 660.0])
        .with_min_inner_size([840.0, 600.0]);
    if let Some(icon) = load_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        // En contrôle à distance, Ctrl+C/X/V doit être transmis au PC hôte
        // et non interprété par le presse-papiers local.
        clipboard_shortcuts: false,
        ..Default::default()
    };

    eframe::run_native(
        APP_NAME,
        options,
        Box::new(|cc| Ok(Box::new(app::AirCastApp::new(cc)))),
    )
}
