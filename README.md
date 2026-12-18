# Lucid Stage

PMX モデル・モーション・カメラ・都市背景・歌詞を、ソフト 1 つで 1 本の MP4 にする映像制作ツールです（MMD 不要）。
Rust 2024 / `wgpu 30` / WGSL。曲解析は [Lucid](https://github.com/sui-sfc/Lucid) の解析エンジン（`lucid-core`）を流用しています。

![合成素材（棒人形・合成曲）での描画例](docs/images/p1_synthetic_demo.jpg)

## 第二段階（P1）でできること

- PMX 2.0 / 2.1 の読み込みと描画: GPU スキニング、親子・IK（CCD）・付与（回転/移動）、頂点モーフ・ボーンモーフ・グループモーフ、テクスチャ・スフィア・トゥーン、輪郭線
- モーション VMD の再生（ボーン・表情・リップ・IK 有効/無効）。カメラ VMD と同じタイムライン・同じベジェ補間
- 髪・スカートの簡易物理（FK の姿勢へ戻るバネ + 角度上限で暴れない。オフも可）
- 都市背景: 3D のビル群（窓の点灯・ネオンの縁・スキャンライン・明滅）、ステージの床（グリッド・輪・反射）、モデルの影、ブルーム
- 曲解析の接続: 構造・サビ・ビートからの光の強弱。最大出力はラスサビ 1 回だけ（クライマックス予算）。解析はキャッシュ
- 歌詞: ビル側面に白で表示（カメラ正面寄り・遮られない面・中央セーフゾーン回避・長い行は 2 段、縦長のビルは縦書き）。確からしさが低い行は小さく弱く。オン/オフ/両版書き出し
- カメラ自動生成（Aメロ=寄る / サビ=引いて回る・2 小節カット / 間奏=都市を横切る / ラスサビ=大きく回り込む、歌詞表示中は速度上限）と VMD 書き出し（読み戻し一致を検証）
- MP4 書き出し: 1080p/30fps（解像度・fps は指定可）、音声 mux。Windows は Media Foundation（GPU エンコーダー自動）、他 OS は ffmpeg。背景のみ（`--no-model`）、PNG 連番（検証用）も可
- 音声付きプレビュー

## 使い方

```bash
# 雛形を作って素材のパスを書く（楽曲・モデル・モーション・カメラはご自身で用意）
lucid-stage new-project tyw.toml

# プレビュー（Space 再生 / ←→ 1 秒・Shift で 10 秒 / Home 先頭 / Y 歌詞 / M モデル / Esc）
lucid-stage stage tyw.toml

# MP4 書き出し（歌詞オン版とオフ版を両方。範囲を秒で指定可）
lucid-stage export tyw.toml --lyrics both --start 60 --end 105

# 背景のみ（従来の背景ジェネレーター用途）
lucid-stage export tyw.toml --no-model --out bg.mp4

# 曲解析からカメラを自動生成して VMD で書き出す
lucid-stage gen-camera tyw.toml --out auto_camera.vmd

# PMX の中身を確認
lucid-stage inspect-pmx model.pmx

# 権利問題の無い合成素材（棒人形・ダンス・合成曲・LRC）で動作確認
lucid-stage generate-stage-demo --out stage-demo
lucid-stage stage stage-demo/demo.toml
```

プロジェクトファイルの項目は [crates/stage-director/project_template.toml](crates/stage-director/project_template.toml) を参照してください。
実装の詳細と確認状況は [docs/P1_REPORT.md](docs/P1_REPORT.md) にあります。

## Workspace 構成

- `crates/vmd-core`: VMD 0002 カメラの解析・書き出し
- `crates/camera-engine`: チャンネル別ベジェ補間・座標変換・投影
- `crates/model-engine`: PMX 解析、モーション VMD、姿勢評価（FK / IK / 付与 / モーフ / 簡易物理）
- `crates/stage-director`: プロジェクト、曲解析（lucid-core）とキャッシュ、演出台本、カメラ自動生成
- `crates/renderer`: `wgpu` 描画（P0 の検証シーン + Stage: モデル・都市・歌詞・ブルーム・NV12 変換）
- `crates/viewer` (`lucid-stage`): プレビュー・書き出し・CLI

---

# P0（カメラ VMD 互換の技術検証）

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