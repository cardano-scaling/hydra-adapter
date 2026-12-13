{
  description = "Hydra adapter service and Rust development environment";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

  outputs = { self, nixpkgs, ... }:
    let
      systems = [ "aarch64-darwin" "x86_64-darwin" "aarch64-linux" "x86_64-linux" ];
    in
    {
      packages = nixpkgs.lib.genAttrs systems (system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          manifest = builtins.fromTOML (builtins.readFile ./Cargo.toml);
          source = pkgs.lib.cleanSourceWith {
            src = ./.;
            filter = path: type:
              pkgs.lib.cleanSourceFilter path type
              && !(builtins.elem (baseNameOf path) [
                "node_modules" "target" "dist" ".cache" ".vite"
                "test-results" "playwright-report" "coverage"
              ]);
          };
        in
        rec {
          signer-web = pkgs.buildNpmPackage {
            pname = "hydra-adapter-signer";
            version = manifest.package.version;
            src = "${source}/web";
            npmDepsHash = "sha256-lywYD1ppmrfaKvTctbEbdGE2UviQJ2FFZh2wiwI22fg=";
            npmFlags = [ "--ignore-scripts" ];
            installPhase = ''
              mkdir -p "$out"
              cp -r dist "$out/"
            '';
          };
          hydra-adapter = pkgs.rustPlatform.buildRustPackage {
            pname = manifest.package.name;
            version = manifest.package.version;
            src = source;
            preBuild = ''
              cp -r ${signer-web}/dist web/dist
            '';
            cargoLock.lockFile = ./Cargo.lock;
            nativeBuildInputs = [ pkgs.cmake ]
              ++ pkgs.lib.optional pkgs.stdenv.hostPlatform.isLinux pkgs.makeWrapper;
            dontUseCmakeConfigure = true;

            # Reqwest initializes its Linux trust store even for HTTP URLs.
            env.SSL_CERT_FILE = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
            postFixup = pkgs.lib.optionalString pkgs.stdenv.hostPlatform.isLinux ''
              wrapProgram "$out/bin/server" \
                --set-default SSL_CERT_FILE "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt"
            '';

            meta = {
              description = "Connect AI agents to Cardano Hydra through A2A";
              homepage = manifest.package.repository;
              license = pkgs.lib.licenses.asl20;
              mainProgram = "server";
              platforms = systems;
            };
          };
          default = hydra-adapter;
        });

      checks = nixpkgs.lib.genAttrs systems (system: {
        default = self.packages.${system}.default;
      });

      devShells = nixpkgs.lib.genAttrs systems (system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          default = pkgs.mkShell {
            packages = with pkgs; [
              rustc
              cargo
              rustfmt
              clippy
              rust-analyzer
              pkg-config
              nodejs
            ];
          };
        });
    };
}
