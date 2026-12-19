# Lucid Stage

SCAN CITY の 3D 都市背景・曲解析・歌詞・自動カメラ・MP4 書き出しに、PMX モデル（ダンスモーション付き）を立たせて 1 本の映像にするツールです（MMD 不要）。
Rust 2024 / `wgpu 30` / WGSL。

![合成素材（棒人形・合成曲）での描画例](docs/images/p1_synthetic_demo.jpg)

## PMX モデル

`view` / `render` / `export-mp4` に `--pmx` と `--motion` を付けると、シルエットの代わりに PMX モデルがステージ中央で踊ります（指定しなければ従来どおりシルエット or 背景のみ）。

- PMX 2.0 / 2.1: GPU スキニング、親子・IK（CCD）・付与（回転/移動）、頂点・ボーン・グループモーフ、テクスチャ・スフィア・トゥーン、輪郭線、床への影
- モーション VMD（ボーン・表情・リップ・IK 有効/無効）。`--motion` は複数指定で合成
- 髪・スカートの簡易物理（`--no-physics` でオフ）
- モデルは背景の明度上限・ブルームの後に描くので、背景に埋もれません

```bash
# プレビュー（曲解析 + 自動カメラ + モデル）
lucid-stage view --audio song.wav --lrc song.lrc --auto-camera --pmx model.pmx --motion dance.vmd

# MP4（歌詞オン版とオフ版を両方、音声付き）
lucid-stage export-mp4 --out out.mp4 --audio song.wav --lrc song.lrc --auto-camera --mux-audio \
    --lyrics both --pmx model.pmx --motion dance.vmd --motion lip.vmd

# PMX の中身を確認
lucid-stage inspect-pmx model.pmx

# 権利問題の無い合成素材（棒人形 PMX・ダンス VMD・合成曲・LRC）で動作確認
lucid-stage generate-stage-demo --out stage-demo
```

`crates/model-engine` が PMX / モーション VMD の解析と姿勢評価、`crates/renderer/src/pmx_model.rs` が描画を担当します。

---

# P0（カメラ VMD 互換の技術検証）

3D 都市ステージ背景の生成・カメラモーション（VMD 0002）互換プレビュー・PNG 連番／MP4 書き出し・曲構造連動カメラ自動生成ツール（Rust 2024 / `wgpu 30` / WGSL）。

> 配布物およびリポジトリには楽曲・歌詞・3D モデル・モーション等の外部素材は同梱しません。ユーザーがローカルに用意した素材を読み込んで利用します。

## Workspace 構成

- `crates/vmd-core`: VMD 0002 カメラデータのバイナリ読み込み・検証・書き出し（GUI / GPU 非依存）
- `crates/model-engine`: PMX 2.0/2.1 解析、モーション VMD、姿勢評価（FK / IK / 付与 / モーフ / 簡易物理）
- 曲解析と街は Lucid 本体のエンジン（git 依存の `lucid-core` / `lucid-city`）。解析結果は JSON キャッシュ、街は Lucid と同じ演出計画で動き、カメラだけ MMD カメラに差し替える
- `crates/camera-engine`: チャンネル別三次ベジェ補間、座標変換・投影行列構築、曲構造連動カメラ自動生成、逆変換＆VMD ラウンドトリップ検証
- `crates/renderer`: SCAN CITY 3D 都市背景、ビル側面 3D 歌詞（白固定・中央セーフゾーン回避）、人型シルエットプレビュー、P0 検証シーン、PNG 連番、MP4 書き出し（Windows Media Foundation / FFmpeg）
- `crates/viewer` (`lucid-stage`): 3D プレビュービューワー & 各種 CLI

## 主なコマンド

```bash
# 全クレートの単体テスト・WGSL シェーダー検証を実行
cargo test --workspace

# 曲解析（構造・ビート・クライマックス予算制を解析し JSON キャッシュ保存）
cargo run -p lucid-stage -- analyze --audio song.mp3 --lrc song.lrc

# 3D ステージプレビュー（SCAN CITY / シルエット / 歌詞 / VMD・音声・LRC の D&D 対応）
cargo run -p lucid-stage -- view camera.vmd --audio song.mp3 --lrc song.lrc --silhouette

# MP4 書き出し（1080p/30fps 既定、歌詞 ON/OFF 一括書き出し・任意音声 mux 対応）
cargo run -p lucid-stage -- export-mp4 \
  --vmd camera.vmd --audio song.mp3 --lrc song.lrc \
  --lyrics both --max-luma 0.85 --out output/stage.mp4

# 曲構造連動カメラ自動生成＋VMD 書き出し（ラウンドトリップ検証付き）
cargo run -p lucid-stage -- auto-camera --audio song.mp3 --lrc song.lrc --out output/auto_camera.vmd

# P0 検証用 PNG 連番出力・カメラ数値ダンプ・Test A〜E フィクスチャ生成
cargo run -p lucid-stage -- generate-fixtures --out fixtures
cargo run -p lucid-stage -- inspect --vmd fixtures/test_a_fixed.vmd --frame 0
cargo run -p lucid-stage -- render --vmd fixtures/test_a_fixed.vmd --scene debug --out output/test_a
```

### プレビュービューワー操作キー

- `Space`: 再生 / 一時停止（30fps）
- `←` / `→`: 1 フレーム移動（`Shift` 併用で 10 フレーム移動）
- `Home` / `End`: 先頭 / 末尾フレームへジャンプ
- `Tab`: SCAN CITY 都市背景 / P0 検証シーン 切り替え
- `S`: 人型シルエットプレビュー ON / OFF
- `T`: ビル側面歌詞表示 ON / OFF
- `C`: テーマカラー切り替え（`MiraiTeal` / `ScanCyan` / `VioletPulse` / `AmberNoir`）
- `[` / `]`: 背景明度上限（`max_luma`）を `0.05` 刻みで調整
- `P`: 現在フレームを 1920×1080 PNG で `output/` へ保存
- `L`: カメラ状態・投影座標・StageCue をコンソール出力
- `Esc`: 終了

詳細は [docs/P0_VERIFICATION_REPORT.md](docs/P0_VERIFICATION_REPORT.md) および [docs/P1_DESIGN_AND_VERIFICATION.md](docs/P1_DESIGN_AND_VERIFICATION.md) を参照してください。