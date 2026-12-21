// Hides the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // The voice engine runs in a second copy of this program (see tts/worker.rs)
    if std::env::args().nth(1).as_deref() == Some("--tts-worker") {
        return linguareader_lib::tts::worker::main();
    }
    linguareader_lib::run()
}
