# P0 技術検証レポート：MMD Camera VMD Import & Rendering Compatibility

## 1. 実装完了モジュール一覧

仕様書 3.1 節の責務分離および `sui-sfc/Lucid`（Rust 2024 / `wgpu 30` / 右手系 Y-up / 深度 `0..1`）との整合性を保ち、以下の 4 クレートを構築しました。

| クレート | 責務 | 依存制約 |
| :--- | :--- | :--- |
| `vmd-core` | VMD 0002 バイナリ解析、先行セクション（Bone/Face）スキップ、61-byte カメラフレーム解析、NaN/Inf・画角・補間値域検査、ソート・重複フレーム警告 | GUI / `wgpu` 非依存 |
| `camera-engine` | チャンネル別三次ベジェ補間（Newton-Raphson + 二分法）、有理数 FPS タイムライン管理、MMD カメラ姿勢復元、`CoordinateConverter`（MMD 左手系 → Lucid 右手系）、`ProjectionBuilder`（透視/平行・深度 `0..1`） | `vmd-core`, `glam` のみ |
| `renderer` | 検証用 3D シーン（XYZ 軸、床グリッド、原点キューブ、基準/遠近感キューブ、球体、奥行き柱、注視点マーカー）、WGSL シェーダー、`SceneRenderer`、`OffscreenPngRenderer`（1920×1080 sRGB PNG） | `vmd-core` 非依存（`EvaluatedCamera` のみ受け取る） |
| `lucid-stage` (`crates/viewer`) | Windows 10/11 向け 3D 検証ビューワー、PNG 連番レンダラー CLI、Test A〜E フィクスチャ生成 CLI、Level 3 数値比較ダンプ CLI | `CameraEngine` / `SceneRenderer` を GUI とオフラインで完全共有 |

---

## 2. テストケース検証状況（TC-001〜TC-014）

| ID | テスト項目 | 自動テスト / 検証結果 | 備考 |
| :--- | :--- | :--- | :--- |
| TC-001 | VMD 読み込み | **PASS** (`vmd_core::tests::tc001_tc002_roundtrip_and_sorting`) | VMD 0002 読込・先行セクションスキップ確認済み |
| TC-002 | カメラフレーム解析 | **PASS** (`vmd_core::tests::tc001_tc002_roundtrip_and_sorting`) | 61-byte 構造・ソート・重複検出確認済み |
| TC-003 | 固定カメラ | **PASS（数学・描画）** / MMD 実機比較待ち | `fixtures/test_a_fixed.vmd` 生成済み・理論投影座標一致 |
| TC-004 | 前後移動 | **PASS（数学・描画）** / MMD 実機比較待ち | `fixtures/test_b_dolly.vmd` 生成済み |
| TC-005 | 左右移動 | **PASS（数学・描画）** / MMD 実機比較待ち | `fixtures/test_c_pan_x.vmd` 生成済み |
| TC-006 | XYZ 回転 | **PASS（数学・描画）** / MMD 実機比較待ち | `fixtures/test_d_rotation.vmd` 生成済み（符号・順序は実機確定対象） |
| TC-007 | ベジェ補間 | **PASS** (`camera_engine::bezier::tests::*`, `evaluator::tests::tc007_*`) | チャンネル別独立評価・極端な制御点の収束確認済み |
| TC-008 | FOV 変更 | **PASS** (`camera_engine::projection::tests::tc008_*`) | `tan(fov/2)` 比率の理論値一致を確認済み |
| TC-009 | Perspective 変更 | **PASS** (`camera_engine::projection::tests::tc009_*`) | 平行投影時の奥行き遠近消失・注視点平面サイズ一致を確認済み |
| TC-010 | 時間軸 | **PASS** (`camera_engine::timeline::tests::tc010_*`) | 有理数 FPS・30fps 正確変換・60fps サブフレーム確認済み |
| TC-011 | PNG 出力 | **PASS**（ヘッドレス 640×360 および 1920×1080 実出力確認済み） | `frame_000000.png` 命名・sRGB 出力・目視確認済み |
| TC-012 | ランダムアクセス | **PASS** (`camera_engine::evaluator::tests::tc007_tc012_*`) | 累積状態を持たない決定的評価を確認済み |
| TC-013 | 不正 VMD | **PASS** (`vmd_core::tests::tc013_*`) | 過小ファイル・VMD 0001・破損・オーバーフロー・NaN・補間値域外を安全にエラー化 |
| TC-014 | 長尺 VMD | **PASS** (`vmd_core::tests::tc014_*`) | 10,000 キーフレームの解析・ソートを 10ms 以内で処理 |

---

## 3. MMD 実機との比較検証手順（Windows 環境）

1. Windows 10/11 64bit 環境で `lucid-stage.exe` をビルド（または GitHub Actions の `lucid-stage-windows-x64` を取得）。
2. Test A〜E のフィクスチャを生成:
   ```powershell
   lucid-stage.exe generate-fixtures --out fixtures
   ```
3. Lucid-Stage 側で 1920×1080 30fps の PNG 連番と数値レポートを出力:
   ```powershell
   lucid-stage.exe render --vmd fixtures\test_a_fixed.vmd --out output\test_a --width 1920 --height 1080
   lucid-stage.exe inspect --vmd fixtures\test_a_fixed.vmd --frame 0 --width 1920 --height 1080
   ```
4. MMD 本体で出力解像度を `1920×1080` / `30fps` に設定し、同一座標の基準オブジェクト（Origin `(0,0,0)`, Right `(10,0,0)`, Up `(0,10,0)`, Forward `(0,0,10)`）を配置して `fixtures\test_a_fixed.vmd` 〜 `test_e_composite.vmd` を読み込み、静止画・連番を出力する。
5. Level 1（静止画重ね合わせ）、Level 2（動作比較）、Level 3（基準点のスクリーン座標差 2px 以内・サイズ誤差 0.5% 以内）を確認する。

---

## 4. 技術的な制約と未解決事項（実機比較での確定対象）

以下の項目は MMD 本体が Windows 専用であり本 Linux 検証環境では直接起動できないため、Windows 実機比較（Step 8）で最終確定する設計としています（すべて単一モジュール内で切り替え可能な構造）。

1. **VMD 回転符号・オイラー回転順序（`camera-engine/src/coordinate.rs`）**
   - 現在は一般的な MMD 仕様である `invert_vmd_rot_x = true`、`R_y(ry) * R_x(rx) * R_z(rz)`（左手系）を既定としている。
   - `Test D`（Yaw / Pitch / Roll）の実機画像比較で軸方向や符号の差異が出た場合、`MmdCameraConvention` で即座に調整可能。
2. **回転補間の細部（`camera-engine/src/evaluator.rs`）**
   - 現在は MMD カメラ標準のオイラー角各成分への独立ベジェ補間（`RotationInterpolationMode::MmdEulerBezier`）を採用。
   - 180° を跨ぐ回転や連続回転時の MMD 実機挙動を `Test D` / 実作品 VMD で確認する。
3. **Perspective OFF（平行投影）のスケール係数（`camera-engine/src/projection.rs`）**
   - 現在は注視点平面上で透視投影とサイズが一致する `half_height = |distance| * tan(fov_y / 2)` を採用。
   - MMD 実機のパース OFF 描画（`test_e_composite.vmd` Frame 90）と比較して係数を確定する。
4. **重複キーフレームの採用ルール（`vmd-core/src/parser.rs`）**
   - 現在は重複を検出して警告ログに記録しつつ `DuplicateFramePolicy::KeepLast` を既定としている。実機挙動に合わせて `KeepFirst` への切替が可能。
5. **Near / Far クリップ面（`camera-engine/src/projection.rs`）**
   - 現在は `near = 0.5`, `far = 10000.0` を既定としている。超近接・超遠景の VMD でクリップ差が出た場合は `ProjectionConfig` で調整する。
