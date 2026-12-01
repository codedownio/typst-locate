{
  inputs.flake-utils.url = "github:numtide/flake-utils";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/7993f34ee47e28a3d607a525aadc6c94b73be728";

  outputs = { self, flake-utils, nixpkgs }:
    flake-utils.lib.eachSystem ["x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin"] (system:
      let
        pkgs = import nixpkgs { inherit system; };
        inherit (pkgs) lib;

        version = lib.removeSuffix "\n" (builtins.readFile ./VERSION);

        src = lib.fileset.toSource {
          root = ./.;
          fileset = lib.fileset.unions [./Cargo.toml ./Cargo.lock ./VERSION ./build.rs ./src ./tests];
        };

        build = p: p.rustPlatform.buildRustPackage {
          pname = "typst-locate";
          inherit version src;
          cargoLock.lockFile = ./Cargo.lock;
          postInstall = lib.optionalString p.stdenv.hostPlatform.isDarwin ''
            ${builtins.readFile ./nix/fix-dylib.sh}
            fix_dylib "$out/bin/typst-locate" libiconv.2.dylib libiconv.dylib
            check_no_nix_refs "$out/bin/typst-locate"
          '';
        };

        packageForGitHub = platform: drv: pkgs.runCommand "typst-locate-${version}-${platform}" {} ''
          mkdir -p to_zip/bin $out
          cp ${drv}/bin/typst-locate to_zip/bin
          cp ${./LICENSE} to_zip/LICENSE
          cp ${./NOTICE} to_zip/NOTICE
          tar -czvf $out/typst-locate-${version}-${platform}.tar.gz -C to_zip .
        '';

      in {
        devShells.default = pkgs.mkShell {
          packages = with pkgs; [cargo clippy rustc rustfmt];
        };

        packages = rec {
          default = build pkgs;
          static = build pkgs.pkgsStatic;
          staticAarch64Linux = build pkgs.pkgsCross.aarch64-multiplatform.pkgsStatic;

          grandCombinedGithubArtifacts = pkgs.symlinkJoin {
            name = "typst-locate-grand-combined-artifacts";
            paths = [
              (packageForGitHub "x86_64-linux" self.packages.x86_64-linux.static)
              (packageForGitHub "aarch64-linux" self.packages.x86_64-linux.staticAarch64Linux)
              (packageForGitHub "x86_64-darwin" self.packages.x86_64-darwin.default)
              (packageForGitHub "aarch64-darwin" self.packages.aarch64-darwin.default)
            ];
          };

          nixpkgsPath = pkgs.writeShellScriptBin "nixpkgsPath.sh" "echo -n ${pkgs.path}";
        };
      });
}
