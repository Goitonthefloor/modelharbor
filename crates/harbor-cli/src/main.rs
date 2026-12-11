//! harbor-cli — ModelHarbor headless CLI and web mode (Phase 6).

fn main() {
    println!("harbor-cli {} (Phase 0 scaffold)", harbor_core::VERSION);
}

#[cfg(test)]
mod tests {
    #[test]
    fn scaffold_compiles() {
        assert!(!harbor_core::VERSION.is_empty());
    }
}
