//! harbor-app — ModelHarbor desktop shell (Tauri v2, Phase 5).
//!
//! Phase 0 scaffold: plain binary, no Tauri yet (added in Phase 5
//! together with the UI bridge).

fn main() {
    println!("harbor-app {} (Phase 0 scaffold)", harbor_core::VERSION);
}

#[cfg(test)]
mod tests {
    #[test]
    fn scaffold_compiles() {
        assert!(!harbor_core::VERSION.is_empty());
    }
}
