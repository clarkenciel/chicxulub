{
  description = "Chicxulub — a desktop Rex client in Rust";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rex.url = "https://pkgs.superlogical.com/rex/nix/preview.tar.gz";
  };

  outputs = { self, nixpkgs, rex }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f {
        inherit system;
        pkgs = nixpkgs.legacyPackages.${system};
        rexPkg = rex.packages.${system}.default;
      });
    in
    {
      devShells = forAllSystems ({ pkgs, rexPkg, ... }: {
        default = pkgs.mkShell {
          # The Rust toolchain, the rex CLI and server, and everything iced's
          # wgpu and tiny-skia renderers need at run time.
          nativeBuildInputs = with pkgs; [ pkg-config ];

          packages = (with pkgs; [
            cargo rustc rust-analyzer clippy rustfmt
            # Pinned fonts, so iced_test snapshots render the same everywhere.
            dejavu_fonts noto-fonts hack-font
          ]) ++ [ rexPkg ];

          buildInputs = with pkgs; [
            wayland libxkbcommon vulkan-loader
            libx11 libxcursor libxi libxrandr
            fontconfig freetype
          ];

          # iced loads these through dlopen, so they must be on the run-time path.
          LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (with pkgs; [
            wayland libxkbcommon vulkan-loader
            libx11 libxcursor libxi libxrandr
            fontconfig freetype
          ]);

          # Keep snapshot rendering deterministic.
          FONTCONFIG_FILE = pkgs.makeFontsConf {
            fontDirectories = [ pkgs.dejavu_fonts pkgs.noto-fonts pkgs.hack-font ];
          };
        };
      });

      packages = forAllSystems ({ pkgs, ... }: {
        default = pkgs.rustPlatform.buildRustPackage {
          pname = "chicxulub";
          version = "0.1.0";
          src = self;
          cargoLock.lockFile = ./Cargo.lock;
          nativeBuildInputs = with pkgs; [ pkg-config copyDesktopItems ];
          buildInputs = with pkgs; [
            wayland libxkbcommon vulkan-loader
            libx11 libxcursor libxi libxrandr
            fontconfig freetype
          ];
          # Everything that names the app says `chicxulub`: the desktop id, the
          # icon, StartupWMClass and the window's application_id must agree, or
          # the compositor cannot tie the window to this entry. It is not
          # `rex-terminal`, because a desktop id is a global namespace and this
          # is a third-party client. This is the only copy of the entry: a
          # second one checked in beside the icons would drift from it.
          desktopItems = [
            (pkgs.makeDesktopItem {
              name = "chicxulub";
              desktopName = "Chicxulub";
              genericName = "Terminal Multiplexer";
              comment = "Desktop client for the rex terminal multiplexer";
              exec = "chicxulub %U";
              icon = "chicxulub";
              terminal = false;
              categories = [ "System" "TerminalEmulator" ];
              startupWMClass = "chicxulub";
            })
          ];
          # The tree under assets/icons already mirrors share/icons, so this is
          # a plain copy.
          postInstall = ''
            mkdir -p $out/share/icons
            cp -r assets/icons/hicolor $out/share/icons/
          '';
          # No release packaging: this is run from the flake.
          doCheck = false;
        };
      });

      # Start an isolated personal rex server, with its state and config in a
      # temporary directory, and print its socket path. REX_AUTOSTART=0 keeps a
      # stray `rex` command from starting a server somewhere else.
      apps = forAllSystems ({ pkgs, rexPkg, system, ... }: {
        test-server = {
          type = "app";
          program = pkgs.lib.getExe (pkgs.writeShellApplication {
            name = "rex-test-server";
            runtimeInputs = [ rexPkg pkgs.coreutils ];
            text = ''
              dir="$(mktemp -d -t rex-test-XXXXXX)"
              export REX_RUNTIME_DIR="$dir/run"
              export XDG_STATE_HOME="$dir/state"
              export XDG_CONFIG_HOME="$dir/config"
              export REX_AUTOSTART=0
              mkdir -p "$REX_RUNTIME_DIR" "$XDG_STATE_HOME" "$XDG_CONFIG_HOME"

              sock="$dir/rex.sock"
              rex -S "unix://$sock" server start

              echo "$sock"
              echo "# A personal server stops about 10s after its last session and" >&2
              echo "# connection close. To stop it now:" >&2
              echo "#   rex -S unix://$sock api call server.stop" >&2
            '';
          });
        };
      });

      checks = forAllSystems ({ pkgs, system, ... }: {
        unit = self.packages.${system}.default.overrideAttrs (_: {
          pname = "chicxulub-unit";
          doCheck = true;
        });

        # The headless iced_test snapshot suite: it draws the real widget tree
        # and asserts on the pixels. tiny-skia rather than wgpu, because the
        # build sandbox has no GPU and a software renderer draws the same
        # frame on every machine.
        snapshots = self.packages.${system}.default.overrideAttrs (_: {
          pname = "chicxulub-snapshots";
          doCheck = true;
          checkPhase = ''
            runHook preCheck
            cargo test --features snapshots --test snapshots
            runHook postCheck
          '';
          ICED_TEST_BACKEND = "tiny-skia";
          # Only the fonts this file names are on the sandbox's font path, so
          # `monospace` resolves to the same face in every run. Outside the
          # sandbox this conf also picks up the host's font directories, so a
          # byte-exact baseline is not portable — which is why the suite
          # asserts on regions and colours rather than on whole images.
          FONTCONFIG_FILE = pkgs.makeFontsConf {
            fontDirectories = [ pkgs.dejavu_fonts pkgs.noto-fonts pkgs.hack-font ];
          };
        });
      } // pkgs.lib.optionalAttrs (system == "x86_64-linux") {
        # Client and server in one VM: a Unix socket only crosses a boundary
        # that shares a kernel, and the server identifies callers by the
        # socket's peer credentials.
        e2e = pkgs.testers.runNixOSTest {
          name = "chicxulub-e2e";
          nodes.machine = { ... }: {
            imports = [ self.nixosModules.rex-test ];
            environment.systemPackages = [ self.packages.${system}.default ];
          };
          testScript = ''
            machine.wait_for_unit("rex.service")
            machine.wait_for_file("/run/rex/server.sock")
            machine.succeed("rex -S unix:///run/rex/server.sock api call server.version")
          '';
        };
      });

      # One server configuration, shared by the container tier and the VM test.
      nixosModules.rex-test = { ... }: {
        imports = [ rex.nixosModules.default ];
        services.rex.enable = true;
        users.users.tester = {
          isNormalUser = true;
          extraGroups = [ "rex" ];
        };
        system.stateVersion = "26.05";
      };

      nixosConfigurations.rex-test = nixpkgs.lib.nixosSystem {
        system = "x86_64-linux";
        modules = [
          self.nixosModules.rex-test
          # This configuration exists to be shared with the container and VM
          # tiers, not to boot on its own, so it carries only enough to
          # evaluate.
          {
            boot.loader.grub.enable = false;
            fileSystems."/" = { device = "/dev/null"; fsType = "ext4"; };
          }
        ];
      };
    };
}
