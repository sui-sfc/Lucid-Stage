# Lucid Stage 第二段階（P1）設計・検証ドキュメント

## 1. 実装完了範囲（P1a / P1b / P1c）

| フェーズ | 機能 | 実装箇所 |
| :--- | :--- | :--- |
| **P1a** | SCAN CITY 系譜 3D 都市背景（ビル群・窓点灯・スキャンライン波・ステージ帯接地・中央セーフゾーン減衰・背景明度上限 `max_luma`・テーマ色 3 色制） | `crates/renderer/src/{city_geometry.rs, city_renderer.rs, theme.rs, shaders/city.wgsl}` |
| **P1a** | MP4 書き出し（1080p/30fps 標準、4K/60fps オプション、Windows ネイティブ Media Foundation H.264+AAC / クロスプラットフォーム FFmpeg、任意音声 mux、歌詞 ON/OFF 一括書き出し） | `crates/renderer/src/{export.rs, export_mf.rs, export_ffmpeg.rs, shaders/nv12.wgsl}` |
| **P1b** | 曲解析接続（MP3/FLAC/WAV/OGG/AAC デコード、BPM・ビート・セクション分割、クライマックス予算制、LRC UTF-8/Shift_JIS・拡張タグ・確からしさ推定、JSON キャッシュ、歌詞なし動作） | `crates/stage-score/src/{decode.rs, analysis.rs, lrc.rs, score.rs, cache.rs}` |
| **P1b** | 3D ビル側面歌詞表示（オン／オフ切替、中央セーフゾーン回避、白固定、`cosmic-text` 日本語/英語ラスタライズ、低確からしさ行の縮小・減光） | `crates/renderer/src/{lyric_wall.rs, shaders/lyric_wall.wgsl}` |
| **P1b** | 人型シルエットプレビュー（中央原点立ち・既存 VMD / 自動カメラ両対応） | `crates/renderer/src/silhouette.rs` |
| **P1c** | カメラ自動生成（セクション別型：Aメロ=ゆっくり寄る、サビ=引いて回る、間奏=都市を横切る、ラスサビ=大きく回り込む、ビート同期、歌詞表示中速度上限、セーフゾーン構図維持）＋最小限手動調整＋カメラ VMD 書き出し＋ラウンドトリップ検証 | `crates/camera-engine/src/{coordinate.rs, auto_camera.rs}`, `crates/vmd-core/src/parser.rs` |

---

## 2. Hand in Hand デモ作成ワークフロー（受け入れ条件 1〜5）

楽曲・歌詞・カメラ VMD・モデル等の外部素材はリポジトリに含めず、ローカル環境で持ち込む前提です。

### 受け入れ条件 1: 既存カメラ VMD で歌詞 ON / OFF 両版の MP4 を一括書き出し

```powershell
# 1. 曲解析（初回のみ解析し .lucid-stage-cache に JSON 保存）
lucid-stage.exe analyze --audio "Hand_in_Hand.mp3" --lrc "Hand_in_Hand.lrc"

# 2. シルエットプレビューで干渉・明度上限を確認（S:シルエット, T:歌詞, C:テーマ, [/]:明度調整）
lucid-stage.exe view "camera.vmd" --audio "Hand_in_Hand.mp3" --lrc "Hand_in_Hand.lrc" --theme mirai --silhouette

# 3. 歌詞 ON / OFF 両版の 1080p/30fps MP4 を一括書き出し（任意で --mux-audio を付与）
lucid-stage.exe export-mp4 `
  --vmd "camera.vmd" `
  --audio "Hand_in_Hand.mp3" `
  --lrc "Hand_in_Hand.lrc" `
  --theme mirai `
  --max-luma 0.58 `
  --lyrics both `
  --out "output\hand_in_hand.mp4"
# -> output\hand_in_hand_lyrics_on.mp4 と output\hand_in_hand_lyrics_off.mp4 が生成される
```

### 受け入れ条件 2・3: 実機比較と 30〜60 秒デモ動画合成

1. P0 検証シーンでの基準点比較には `--scene debug` と `render` / `inspect` をそのまま利用できます。
2. タイムラインはフル尺を保持し、デモ用の 30〜60 秒（サビ含む）は `--start` / `--end` または動画編集ソフト側で切り出します。
3. 実機比較で回転符号や平行投影係数の微調整が必要になった場合は、`camera-engine/src/coordinate.rs` の `MmdCameraConvention` および `camera-engine/src/projection.rs` の `ProjectionConfig` の 1 箇所を変更するだけで全機能（読み込み・自動生成・書き出し・描画）に連動します。

### 受け入れ条件 4: 自動生成カメラ＋VMD 書き出し（ラウンドトリップ一致）

```powershell
# 自動生成カメラを VMD 書き出し（書き出し前にラウンドトリップ検証を自動実行）
lucid-stage.exe auto-camera `
  --audio "Hand_in_Hand.mp3" `
  --lrc "Hand_in_Hand.lrc" `
  --out "output\auto_camera.vmd"

# 最小限の手動調整を行う場合 (--adjust idx:dx,dy,dz:distance_delta:fov)
lucid-stage.exe auto-camera `
  --audio "Hand_in_Hand.mp3" `
  --lrc "Hand_in_Hand.lrc" `
  --adjust "2:0,1.0,0:-4.0:34" `
  --out "output\auto_camera_adjusted.vmd"

# 生成した VMD を使って背景 MP4 を書き出し、同じ VMD をモデル側レンダリングへ適用
lucid-stage.exe export-mp4 `
  --vmd "output\auto_camera.vmd" `
  --audio "Hand_in_Hand.mp3" `
  --lrc "Hand_in_Hand.lrc" `
  --lyrics both `
  --out "output\auto_demo.mp4"
```

### 受け入れ条件 5: 権利・クレジット確認チェックリスト（公開前）

- [ ] 楽曲・音源の利用規約・動画投稿可否・クレジット表記を確認済み
- [ ] 使用モデル・モーション・カメラ VMD の各 readme 規約（クレジット・商用/投稿条件・改変可否）を確認済み
- [ ] 歌詞表示（オン版）の権利・許諾を確認済み（未許諾時は歌詞オフ版を使用）
- [ ] 外部素材ファイル（音声・歌詞・VMD・モデル・動画）がリポジトリに含まれていないことを確認済み

---

## 3. 自動テスト・検証結果

- `cargo test --workspace`: **全 32 テスト合格（警告ゼロ）**
  - `stage-score`: 3 passed（音声 WAV デコード、BPM/セクション分割＆ラスサビ単一クライマックス予算制、LRC 解析＆確からしさ、JSON キャッシュヒット）
  - `vmd-core`: 5 passed（TC-001/002/013/014、VMD 0002 解析＆書き出し）
  - `camera-engine`: 17 passed（TC-003〜010/012、自動カメラ生成、モデル画角セーフ制約、最小手動調整、VMD 逆変換＆ラウンドトリップ `< 0.05px` 一致）
  - `renderer`: 5 passed（`naga 30` による `scene.wgsl` / `city.wgsl` / `lyric_wall.wgsl` / `nv12.wgsl` 全 4 本の WGSL 検証、SCAN CITY・シルエットジオメトリ検証、ビル側面歌詞の中央セーフゾーン回避検証、BT.709 NV12 変換＆ON/OFF 二重出力パス検証）
  - `lucid-stage`: 2 passed（Test A〜E フィクスチャ検証、手動調整 CLI パーサー検証）
- ヘッドレス E2E 検証: 合成音声＋日本語/英語 LRC を用い、`analyze`（キャッシュミス→ヒット確認）→ `auto-camera`（VMD 書き出し＋ラウンドトリップ誤差 `0.0000px`）→ `1920×1080` SCAN CITY レンダリング（歌詞 ON＋シルエット ON / ラスサビ歌詞 OFF）を実行し出力画像を目視確認済み。
