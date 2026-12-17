{
  description = "korsai — whole-workspace Rust linter against AI slop via rustc_driver";

  nixConfig = {
    extra-substituters = [ "https://pfaulabs.cachix.org" ];
    extra-trusted-public-keys = [
      "pfaulabs.cachix.org-1:hvoz5TibQUn3DroaF54+aqVVPEJTLpgsQpzAb5niPQo="
    ];
  };

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    flake-parts.url = "github:hercules-ci/flake-parts";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = inputs@{ flake-parts, nixpkgs, rust-overlay, ... }:
    let
      cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
      version = cargoToml.package.version;

      mkKorsai = pkgs:
        let
          rustToolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
          rustPlatform = pkgs.makeRustPlatform {
            cargo = rustToolchain;
            rustc = rustToolchain;
          };
        in
        rustPlatform.buildRustPackage {
          pname = "korsai";
          inherit version;

          src = pkgs.lib.cleanSourceWith {
            src = ./.;
            filter = path: type:
              let
                base = baseNameOf path;
              in
              !(base == "target" || base == "dist" || base == ".git")
              && pkgs.lib.cleanSourceFilter path type;
          };

          cargoLock.lockFile = ./Cargo.lock;
          cargoBuildFlags = [ "--bins" ];

          nativeBuildInputs = [ pkgs.makeWrapper ];
          buildInputs = pkgs.lib.optionals pkgs.stdenv.isDarwin [ pkgs.zlib pkgs.libiconv ];

          # Full integration tests run cargo/rustc checks in CI; keep the package build fast
          # and verify runtime execution via the `checks.smoke` derivation.
          doCheck = false;

          postInstall = ''
            wrapProgram "$out/bin/korsai" \
              --set-default KORSAI_SYSROOT "${rustToolchain}"
            wrapProgram "$out/bin/cargo-korsai" \
              --set-default KORSAI_SYSROOT "${rustToolchain}"
          '';

          meta = {
            description = "Whole-workspace Rust linter for the structural bloat coding agents leave behind";
            homepage = "https://github.com/PfauLabs/korsai";
            license = pkgs.lib.licenses.mit;
            mainProgram = "korsai";
            platforms = pkgs.lib.platforms.unix;
          };
        };
    in
    flake-parts.lib.mkFlake { inherit inputs; } {
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];

      flake.overlays.default = final: prev:
        let
          pkgsWithRust = import nixpkgs {
            system = final.stdenv.hostPlatform.system;
            overlays = [ (import rust-overlay) ];
          };
        in
        {
          korsai = mkKorsai pkgsWithRust;
        };

      perSystem = { system, ... }:
        let
          pkgs = import nixpkgs {
            inherit system;
            overlays = [ (import rust-overlay) ];
          };
          rustToolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
          korsai = mkKorsai pkgs;
        in
        {
          packages = {
            inherit korsai;
            default = korsai;
          };

          apps = {
            korsai = {
              type = "app";
              program = "${korsai}/bin/korsai";
            };
            default = {
              type = "app";
              program = "${korsai}/bin/korsai";
            };
          };

          devShells.default = pkgs.mkShell {
            packages = [
              rustToolchain
              pkgs.just
            ];
          };

          checks.smoke = pkgs.runCommand "korsai-nix-smoke" {
            nativeBuildInputs = [
              korsai
              pkgs.stdenv.cc
            ];
          } ''
            set -euo pipefail
            export HOME="$TMPDIR/home"
            mkdir -p "$HOME"

            actual="$(korsai --version)"
            test "$actual" = "korsai ${version}"
            actual_cargo="$(cargo-korsai korsai --version)"
            test "$actual_cargo" = "korsai ${version}"

            # Run a real whole-workspace check inside the offline Nix sandbox to prove
            # korsai-driver, rustc, cargo, and librustc_driver all resolve cleanly.
            mkdir -p "$TMPDIR/demo/src"
            cat > "$TMPDIR/demo/Cargo.toml" <<'EOF'
            [package]
            name = "demo"
            version = "0.1.0"
            edition = "2024"
            EOF
            cat > "$TMPDIR/demo/src/main.rs" <<'EOF'
            fn main() {
                let value = 2 + 2;
                assert_eq!(value, 4);
            }
            EOF

            korsai check "$TMPDIR/demo"
            touch "$out"
          '';
        };
    };
}
