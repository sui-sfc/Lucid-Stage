# Lucid-Stage

MMD Camera VMD Import & Rendering Compatibility (P0 Technical Spike)

Rust 2024 / `wgpu 30` / WGSL による、MMD カメラモーション（VMD 0002）読み込み・補間・座標変換・投影再現・3D 検証ビューワー・PNG 連番レンダリング基盤です。

## Workspace 構成

- `crates/vmd-core`: VMD 0002 バイナリパーサー・バリデータ（GUI / GPU 非依存）
- `crates/camera-engine`: チャンネル別三次ベジェ補間・有理数 FPS タイムライン・MMD 姿勢復元・座標変換・投影行列ビルダー
- `crates/renderer`: `wgpu` / WGSL 検証用 3D シーン描画・オフスクリーン sRGB PNG キャプチャ（`vmd-core` 非依存）
- `crates/viewer` (`lucid-stage`): 3D デバッグビューワー & PNG 連番 / 数値比較 / フィクスチャ生成 CLI

## クイックスタート

```bash
# 全クレートの単体テスト・WGSL シェーダー検証を実行
cargo test --workspace

# 仕様書 10.3 の検証用テストカメラ VMD (Test A〜E) を生成
cargo run -p lucid-stage -- generate-fixtures --out fixtures

# 指定フレームのカメラ状態・Projection Matrix・基準点スクリーン座標をダンプ
cargo run -p lucid-stage -- inspect --vmd fixtures/test_a_fixed.vmd --frame 0

# PNG 連番レンダリング (既定 1920x1080, 30fps, sRGB, frame_000000.png 形式)
cargo run -p lucid-stage -- render --vmd fixtures/test_e_composite.vmd --out output/test_e

# 3D 検証ビューワーを起動 (VMD ドラッグ&ドロップ対応)
cargo run -p lucid-stage -- view fixtures/test_e_composite.vmd
```

### ビューワー操作キー

- `Space`: 再生 / 一時停止（30fps）
- `←` / `→`: 1 フレーム移動（`Shift` 併用で 10 フレーム移動）
- `Home` / `End`: 先頭 / 末尾キーフレームへジャンプ
- `P`: 現在フレームを 1920×1080 PNG で `output/` へ保存
- `L`: 現在フレームのカメラ詳細・基準点投影座標をコンソール出力
- `Esc`: 終了

詳細は [docs/P0_VERIFICATION_REPORT.md](docs/P0_VERIFICATION_REPORT.md) を参照してください。