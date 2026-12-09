{
  lib,
  stdenv,
  rustPlatform,
  pkg-config,
  wrapGAppsHook4,
  installShellFiles,
  gtk4,
  gtk4-layer-shell,
  wayland,
  libxkbcommon,
  glib,
  cairo,
  pango,
  gdk-pixbuf,
  graphene,
  grim,
  wl-clipboard,
  libnotify,
  tesseract,
  zbar,
  wf-recorder,
  ffmpeg,
  wireplumber,
  pipewire,
  xdg-utils,
  fetchurl,
  runCommand,
  ocrLanguages ? [
    "eng"
    "tur"
  ],
  withOcr ? true,
  withQr ? true,
  withRecording ? true,
  withGrim ? true,
  withWlClipboard ? true,
  withOcrModels ? lib.any (
    l:
    builtins.elem (lib.removeSuffix "_vert" l) [
      "jpn"
      "chi_sim"
      "chi_tra"
      "kor"
    ]
  ) ocrLanguages,
}:

let
  cargo = lib.importTOML ../Cargo.toml;
  source = "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0";
  model =
    path: hash:
    fetchurl {
      url = "${source}/${path}";
      inherit hash;
    };
  models = runCommand "screepy-ocr-models" { } ''
    mkdir -p $out
    ln -s ${model "onnx/PP-OCRv5/det/ch_PP-OCRv5_det_mobile.onnx" "sha256-TZfESiDTCoGq0IfWo5awj3hsRjV0Kvw5H2Yh9caueK4="} $out/ch_PP-OCRv5_det_mobile.onnx
    ln -s ${model "onnx/PP-OCRv5/rec/ch_PP-OCRv5_rec_mobile.onnx" "sha256-WCX8fr+ErnpBK+BJggtNhtd2IPIEoEFpewSUZpsXQsU="} $out/ch_PP-OCRv5_rec_mobile.onnx
    ln -s ${model "paddle/PP-OCRv5/rec/ch_PP-OCRv5_rec_mobile/ppocrv5_dict.txt" "sha256-0Zeen3lMRkwNLgtwp/4U3ZeOncZEwOcfFBWM34NCrxs="} $out/ppocrv5_dict.txt
    ln -s ${model "onnx/PP-OCRv5/rec/korean_PP-OCRv5_rec_mobile.onnx" "sha256-zW4upQ9pQ8pyceuMVqh3pakHILcEf+nEGi5UGiV3PJs="} $out/korean_PP-OCRv5_rec_mobile.onnx
    ln -s ${model "paddle/PP-OCRv5/rec/korean_PP-OCRv5_rec_mobile/ppocrv5_korean_dict.txt" "sha256-qIBxxowBcHSJuqeevgQFt761zKIp9PyUzD75kjKIAtc="} $out/ppocrv5_korean_dict.txt
  '';
  runtime = [
    libnotify
    xdg-utils
  ]
  ++ lib.optional withGrim grim
  ++ lib.optional withWlClipboard wl-clipboard
  ++ lib.optional withOcr (tesseract.override { enableLanguages = ocrLanguages; })
  ++ lib.optional withQr zbar
  ++ lib.optionals withRecording [
    wf-recorder
    ffmpeg
    wireplumber
    pipewire
  ];
in
rustPlatform.buildRustPackage {
  pname = cargo.package.name;
  inherit (cargo.package) version;

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../src
      ../assets
      ../examples
      ../site/index.html
      ../LICENSE
      ../packaging/screepy.service
      ../packaging/screepy.desktop
    ];
  };

  cargoLock.lockFile = ../Cargo.lock;

  nativeBuildInputs = [
    pkg-config
    wrapGAppsHook4
    installShellFiles
  ];

  buildInputs = [
    gtk4
    gtk4-layer-shell
    wayland
    libxkbcommon
    glib
    cairo
    pango
    gdk-pixbuf
    graphene
  ];

  preFixup = ''
    gappsWrapperArgs+=(--prefix PATH : ${lib.makeBinPath runtime})
  '';

  postInstall = ''
    install -Dm644 LICENSE $out/share/licenses/screepy/LICENSE
    install -Dm644 packaging/screepy.desktop $out/share/applications/screepy.desktop
    substituteInPlace $out/share/applications/screepy.desktop \
      --replace-fail "Exec=/usr/bin/screepy" "Exec=$out/bin/screepy"
  ''
  + lib.optionalString withOcrModels ''
    mkdir -p $out/share/screepy
    ln -s ${models} $out/share/screepy/models
  ''
  + lib.optionalString (stdenv.buildPlatform.canExecute stdenv.hostPlatform) ''
    $out/bin/screepy manpage man
    installManPage man/*.1
    installShellCompletion --cmd screepy \
      --bash <($out/bin/screepy completions bash) \
      --fish <($out/bin/screepy completions fish) \
      --zsh <($out/bin/screepy completions zsh)
  '';

  meta = {
    description = "Screenshot, screen recording, OCR and QR tool for Hyprland, Sway and other layer-shell Wayland compositors";
    license = lib.licenses.mit;
    platforms = lib.platforms.linux;
    mainProgram = "screepy";
  };
}
