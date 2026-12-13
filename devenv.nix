{ pkgs, lib, ... }:

let
  runtimeLibs = with pkgs; [
    stdenv.cc.cc.lib
    zlib
    openssl
  ];
in
{
  languages.rust = {
    enable = true;
    channel = "stable";
    components = [ "rustc" "cargo" "clippy" "rustfmt" "rust-analyzer" ];
  };

  languages.python = {
    enable = true;
    version = "3.12";
    venv = {
      enable = true;
      requirements = ''
        maturin>=1.7,<2.0
        qiskit>=1.2
        cirq-core>=1.4
        ipython>=8.0
        pytest>=8.0
      '';
    };
  };

  packages = with pkgs; [
    pkg-config
    openssl
    patchelf
    elan
  ];

  # Ensure manylinux wheels (Qiskit Rust extensions, NumPy, SciPy) locate libstdc++ & libz
  env.LD_LIBRARY_PATH = lib.makeLibraryPath runtimeLibs;

  scripts = {
    build-wheel.exec = ''
      maturin develop --release
    '';
    test-all.exec = ''
      cargo test
      maturin develop
      pytest -v
    '';
    verify-lean.exec = ''
      (cd verification && lake build)
    '';
  };

  enterShell = ''
    echo "rustsetta dev shell ready ($(rustc --version), $(python --version))"
    echo "Run 'cargo test' for pure-Rust tests or 'test-all' for full Rust + Python verification."
  '';
}
