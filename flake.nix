{
  inputs = {
    fenix = {
      url = "github:nix-community/fenix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    alejandra = {
      url = "github:kamadorueda/alejandra/4.1.0";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    flake-utils.url = "github:numtide/flake-utils";
    naersk.url = "github:nix-community/naersk";
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    nix-appimage.url = "path:nix-appimage";
  };

  outputs = {
    self,
    fenix,
    flake-utils,
    nixpkgs,
    alejandra,
    nix-appimage,
    ...
  } @ inputs:
    flake-utils.lib.eachDefaultSystem (system: let
      pkgs = (import nixpkgs) {inherit system;};
      lib = pkgs.lib;

      fenix' = fenix.packages.${system};

      supportedTargets = [
        "x86_64-unknown-linux-gnu"
        "x86_64-unknown-linux-musl"
        "x86_64-apple-darwin"
        "aarch64-unknown-linux-gnu"
        "aarch64-unknown-linux-musl"
        "aarch64-apple-darwin"
      ];

      allBinaries = [
        {
          package = "irohad";
          binary = "iroha3d";
        }
        {
          package = "iroha_cli";
          binary = "iroha";
        }
        {
          package = "iroha_kagami";
          binary = "kagami";
        }
      ];

      allExecutables = map (target: target.binary) allBinaries;

      # HACK: A hook to filter out darwin-specific flags when cross-compiling.
      # Those flags being there in the first place is either a bug in nixpkgs or me
      # completely misunderstanding how cross-compilation works
      setupHookDarwinCross =
        pkgs.makeSetupHook {name = "darwin-iroha-hook";}
        (pkgs.writeScript "darwin-iroha-hook.sh" ''
          fixupCFlagsForDarwin() {
              cflagsFilter='s|-F[^ ]*||g;s|-iframework [^ ]*||g;s|-isystem [^ ]*||g;s|  *| |g'
              ldFlagsFilter='s|/nix/store/[^-]*-apple-framework-CoreFoundation[^ ]*||g'

              echo "Filtering CFLAGS"
              export NIX_CFLAGS_COMPILE="$(sed "$cflagsFilter" <<< "$NIX_CFLAGS_COMPILE")"

              echo "Filtering LDFLAGS"
              export NIX_LDFLAGS="$(sed "$ldFlagsFilter;$cflagsFilter" <<< "$NIX_LDFLAGS")"
          }
          preBuildHooks+=(fixupCFlagsForDarwin)
        '');

      # Build an Iroha derivation
      mkIroha = {
        target ? system, # target arch to build for
        binaries ? allBinaries, # package/binary targets to build
        name ? "iroha", # resulting derivation name
        features ? [], # additional feature list forwarded to cargo
        ...
      } @ args: let
        systemTriple = (lib.systems.elaborate system).config;
        targetTriple = (lib.systems.elaborate target).config;
        isCross = systemTriple != targetTriple;
        includesDaemon = builtins.any (binary: binary.package == "irohad") binaries;
        needsCuda = includesDaemon && (lib.hasInfix "-linux-" targetTriple || lib.hasInfix "-windows-" targetTriple);
        releaseFeatures = lib.unique features;
        toolchainHost = fenix'.stable;
        toolchainTarget =
          fenix'.targets.${targetTriple}.stable;
        toolchain = fenix'.combine [
          toolchainHost.rustc
          toolchainHost.cargo
          toolchainHost.rustfmt
          toolchainTarget.rust-std
        ];
        pkgsCross = (import nixpkgs) {
          localSystem = system;
          crossSystem = target;
          config.allowUnsupportedSystem = true;
        };
        naersk = pkgsCross.buildPackages.callPackage inputs.naersk {
          cargo = toolchain;
          rustc = toolchain;
        };
      in
        naersk.buildPackage rec {
          pname = name;
          version =
            (builtins.fromTOML
              (builtins.readFile ./Cargo.toml))
            .workspace
            .package
            .version;

          src = ./.;

          # Tracked upstream issue: fails due to https://github.com/rust-lang/cargo/issues/10368
          # Either try a workaround, or wait for resolution
          # doDoc = true;
          # doDocFail = true;

          nativeBuildInputs = with pkgsCross.buildPackages;
            [
              pkg-config
              libiconvReal
              stdenv.cc
              binutils
            ]
            # If cross-compiling FROM darwin, need to fixup build flags
            ++ lib.optional (pkgs.stdenv.isDarwin && isCross)
            setupHookDarwinCross;

          buildInputs = with pkgsCross;
            [
              openssl.dev
              libiconvReal
              zlib
            ];
          # The Darwin stdenv supplies its current Apple SDK, including Security.

          cargoBuildOptions = default:
            default
            ++ ["--target" targetTriple]
            ++ builtins.concatMap (target: ["-p" target.package "--bin" target.binary]) binaries
            ++ (if releaseFeatures == [] then [] else ["--features" (builtins.concatStringsSep "," releaseFeatures)]);

          # Inventory only: Rust owns source approval and signed bundle admission.
          preBuild = lib.optionalString needsCuda ''
            cuda_inputs=0;
            for input in aes.ptx bitonic_sort.ptx bn254.ptx poseidon.ptx sha256.ptx sha256_leaves.ptx sha256_pairs_reduce.ptx sha3.ptx signature.ptx vector.ptx provenance.v1 provenance.v1.pub provenance.v1.sig; do
              if [ ! -e "crates/ivm/cuda/''${input}" ] && [ ! -L "crates/ivm/cuda/''${input}" ]; then continue; fi;
              test -f "crates/ivm/cuda/''${input}" && test ! -L "crates/ivm/cuda/''${input}" || exit 1;
              cuda_inputs=$((cuda_inputs + 1));
            done;
            case "$cuda_inputs" in 0|13) ;; *) echo "Incomplete IVM CUDA bundle" >&2; exit 1 ;; esac;
          '';
          CARGO_BUILD_TARGET = targetTriple;

          CC =
            if isCross
            then "${pkgsCross.stdenv.cc}/bin/${target}-cc"
            else "${pkgsCross.stdenv.cc}/bin/cc";
          TARGET_CC = CC;
          RUSTFLAGS = "-C linker=${CC}";

          VERGEN_IDEMPOTENT = true;
          VERGEN_GIT_SHA = self.rev or "?dirty tree?";

        };

      mkTargets = { features, suffix }:
        builtins.listToAttrs (map (target: {
          name = target;
          value = mkIroha {
            inherit target;
            binaries = [
              {
                package = "irohad";
                binary = "iroha3d";
              }
            ];
            name = "iroha${suffix}-${target}";
            features = features;
          };
        }) supportedTargets);
      in rec {
        inherit mkIroha;

      packages.iroha3 = mkIroha {
        name = "iroha3";
        features = [];
      };

      packages.default = packages.iroha3;

      packages.appimage = nix-appimage.mkappimage.${system} {
        drv = packages.iroha3;
        name = "iroha3";
        executable = "iroha3d";
      };

      packages.targets = mkTargets {
        features = [];
        suffix = "3";
      };

      apps =
        {
          default = {
            type = "app";
            program = "${self.packages.${system}.default}/bin/iroha3d";
          };
          iroha3 = {
            type = "app";
            program = "${self.packages.${system}.iroha3}/bin/iroha3d";
          };
        }
        // builtins.listToAttrs (map (bin: {
            name = bin;
            value = {
              type = "app";
              program = "${self.packages.${system}.default}/bin/${bin}";
            };
          })
          allExecutables);

      checks = {
        # Shielded Merkle golden vectors check: runs the golden test for iroha_crypto
        shielded-merkle = pkgs.stdenv.mkDerivation {
          pname = "shielded-merkle-vectors-check";
          version = "1";
          src = ./.;
          nativeBuildInputs = with pkgs; [
            pkg-config
            openssl.dev
            libiconvReal
            zlib
          ] ++ [
            (fenix'.combine [
              fenix'.stable.rustc
              fenix'.stable.cargo
              fenix'.stable.rustfmt
            ])
          ];
          buildPhase = ''
            bash scripts/ci_check_shielded_merkle.sh -- -q
          '';
          installPhase = ''
            mkdir -p $out
            echo ok > $out/result
          '';
        };
      };

      formatter = alejandra.packages.${system}.default;

      devShells.default = let
        toolchainPkgs = fenix'.stable;
        toolchain = fenix'.combine [
          toolchainPkgs.rustc
          toolchainPkgs.cargo
          toolchainPkgs.clippy
          toolchainPkgs.rustfmt
          toolchainPkgs.rust-std
        ];
      in
        pkgs.mkShell {
          nativeBuildInputs = with pkgs; [
            pkg-config
            openssl.dev
            libiconvReal
            zlib
            toolchain
            fenix'.rust-analyzer
          ];

        };
    });
}
