# CLAUDE.md

## 設計哲学

コンセプト: **思考の速度で日本語を書ける開発者向け IME**(Speed of Thought — SPEC.md)。
「速さ」= 思考の非中断: hot path 即答 / 1発目精度 (top-1 受容率) / 操作・視線の中断最小化。
設計判断で迷ったら「ユーザーの思考を止めるか?」で判定する。

- **辞書がソースオブトゥルース**: 言語知識は辞書 + POS + 接続コストに宿る。個別語のコード分岐は禁止。構造問題 (分節・Viterbi) をコスト調整で偽装しない
  - 分かっている辞書の誤り (誤った POS など) を入れない。触る辞書データの既知の誤りは残さない — 挙動不変や計測の閾値は理由にならない (辞書の歪みはアルゴリズム側の補償を呼び、誤り同士が打ち消し合って隠れる)。直して崩れる順位は、語のコストを語として妥当な値 (別の誤りの打ち消しではなく、語の性質か before/after の計測に根拠があるもの) に直すか構造で扱い、その扱いと同時かそれより後にマージする。閾値超過での停止規則はそのまま — 狭まるのは停止後の打ち手 (誤りを残す・結果を見て閾値を緩める、は選択肢に入らない)
  - 範囲は lexime が持つ辞書データ (Mozc 上流の値は対象外)。curated ソース (symbols / extras) は行ごとに POS を id.def のタグ名で書き、ビルド時に pin の id.def から解決する (許可タグの閉集合はコードが正)。extras の POS は (固有名詞か普通名詞か、その下位区分)、Mozc が同じ種類の語に付けている POS の多数派に合わせる — 代表語ごとに、その語の持つ区分に 1 票ずつ数え (最安ではない)、票を持つ代表語の数の過半の票を得て、かつ単独で最多の区分。Mozc に同じ種類の語が無い時と、最多が同数か、過半の票を得た区分が無い (割れ) 時だけ、語の意味で決める。固有名詞行の cost は、POS を決めた同じ代表語の、その区分の Mozc エントリの cost の中央値 (語ごとの最安、端数切り捨て、Mozc の生の値。cost-override の行は行コメントの計測値)。(代表語・件数・n・中央値は TSV の節コメント、POS と cost の規則の全文は extras の許可タグの定数の doc)
- **狭く厳選**: 辞書拡充は curated + 必要性駆動 (user_dict seed)。bulk merge 禁止
- **学習データはユーザーの資産**: 破損・削除・復元をサイレントにしない。個人の入力内容 (history / commit-log / audit 出力) を PR・issue に貼らない — 集計値のみ
- **正しさは構造で守る**: 世代整合は epoch、並行性は単一所有 + snapshot、キャッシュはトランザクション + 原子 swap。lock guard を callback 越しに持たない
- **UniFFI 境界**: Rust が単一真実源。panic 越境・main thread ブロック・サイレント失敗禁止

## 設計規律

- 場当たり的 reactive fix 禁止。新しい型・rewriter・特例の前に既存の抽象 (辞書層 / POS / コスト / 既存 rewriter) で解決できないか考える
- 同種処理は単一の正準形に収束させる。dead code・後方互換 shim は削除。ただしオンディスク形式 (履歴 / user_dict / 設定) の変更は migration 必須
- コスト・重み変更は「直る側」だけでなく「壊れる側」も実測してから採用する (§変換精度テスト)
- 不変条件が交差する大きめの work は multi-PR に分割し、実装前に `/lexime-plan-review` を通す
- 大型 refactor の見送りは発動条件つきで記録する。コンセプトに効かない理想化はしない
- 並行 Claude セッションあり: コミットするブランチは専用 worktree で隔離

## ビルド・テスト

```bash
# build する mise task はすべて先に supply-chain screen (scripts/screen.sh) を通す (mise run test-task-screen が検査) — Cargo.lock が origin/main と違えば、その変更エントリを (origin/main が無ければ全依存を) crates.io に問い合わせるので、初見のエントリがあるとオフラインでは落ちる。screen を通らない素の cargo は依存変更の後に mise task より先に走らせない。
# Rust lint + test。lint (fmt --check + clippy -D warnings) は CI と同じ固定 toolchain
# (engine/lint-toolchain.txt) で走る。コマンドとフラグの定義は mise.toml の [tasks.lint] だけ。
# --all-targets は必須: bench はこれ以外のゲートに載らない — #299
# 素の cargo fmt / clippy で代用しない — stable は固定版とずれ得る。整形は mise run fmt。
# mise run lint が走らない環境 (固定 toolchain を取得できない Codex cloud 等) では lint は CI に委ねる
mise run test

# アプリビルド・インストール
mise run build && mise run install && mise run reload
```

### 計測の道具

使い方は各ファイルの先頭コメントが正。出力のうち PR / issue に貼るのは集計値だけ (§設計哲学)。

- `scripts/replay-window.py` — 撤回条件 (PR-G 型) の窓: rank>0 の充足数 (`count`) と、前後 2 腕 (腕 = binary, dict, conn の組。腕ごとに全部明示し、各 sha256 を記録) での同 `--now` replay (`--all-ranks` で窓の行範囲の rank 0 を含む全選択。両腕とも PR2a-t 以降の lextool)
- `scripts/bench/build-probe.sh` + `probe-bench.py wall|ins` — 別ビルド (腕) どうしの A/B: 腕 (binary, dict, conn の組。辞書だけ違う腕も可。腕は `name=binary:dict:conn` の 1 形式) ごとの lextool / speed probe / dict / conn のビルド (clean な worktree だけ。sha256 つき) と、凍結履歴・同 `--now` での A/A 付き round-robin の速度・命令数。同一計算の判定は命令数で行う (wall はコード配置だけで ±5% 動く)。同一ツリー内の関数単位の計測は `mise run bench` (criterion)

## ワークフロー

main に直接コミットしない。必ず以下の流れで作業する:

1. `git fetch origin && git worktree add -b <type>/<topic> <dir> origin/main` で専用 worktree にブランチを切る（§設計規律: 並行セッションと tree を共有しない）
2. 変更をコミットする（Conventional Commits: `feat`, `fix`, `refactor`, `docs`, `chore`）
3. push 前に `/pre-push` を通す（fmt → verify → /simplify → /code-review → /lexime-review の 5 段ゲート。post-push レビューは single-shot なので深さはここで確保する）。ゲートが編集を生んだら（fmt / /simplify auto-apply / fix 適用）追加コミットしてから次へ
4. `git push -u origin <branch>` で push する
5. `gh pr create` で PR を作成する。未チェックのテストプランがある場合は先に済ますこと
6. コードの変更を含む PR はレビュー対応後にマージする（後述）
7. `gh pr merge {number} --merge` でマージする（`--delete-branch` は付けない — 下記）

`--delete-branch` を付けない理由: gh ≥2.99 は PR の branch を checkout している別 worktree を `git worktree remove` する。そこが Orca ワークスペースや並行セッションの cwd だと、セッションごと消える (#354)。remote branch はリポジトリ設定 `delete_branch_on_merge` が消す。ローカルの worktree / branch は、誰も使っていないと分かっている時だけ消す（分からなければ残す。Orca ワークスペースは Orca から片付ける）

### PR レビュー対応フロー

外部レビュー (OpenAI Codex) は routine PR は `/external-review` スキル (single-pass triage)、高 stakes / 高 blast-radius PR は `/external-converge` スキル (収束ループ) で対応する。reviewer の詳細 (bot 名、trigger、fetch の罠、latency) は `.claude/skills/external-review/project.md` / `.claude/skills/external-converge/project.md` の overlay に記載。Codex へのレビュー観点の供給は `AGENTS.md` の `## Review guidelines` 節 (pointer-only、SSoT は本ファイル)。

このリポジトリ固有の運用ルール:

- **Codex automatic review は全 PR に付くが、信頼しない** (chatgpt.com/codex 設定。不発がある — #301)。初回も再レビューも PR コメント `@codex review` を自分で投稿する (overlay の `auto_review_trusted: false`)。`review` 以外の `@codex <指示>` は Codex cloud task として実行される (同じ Pro 課金)。応答者の identity 確認は overlay の Identity caveat 参照
- **CI 確認**: `gh pr checks {number}` で全チェック pass を確認
- **マージ前にユーザー確認**: CI pass + レビュー対応完了後でも、`gh pr merge` の前に必ずユーザーに確認を取る (`gh pr merge --auto` 禁止)。PM が中継した承認もこの確認に当たる (次項)
- **PM / driver の判断経路**: PM セッションが driver セッションに作業を渡した時、driver はユーザの判断が要る事項 (push / PR 作成 / マージ / 設計判断) をユーザに直接聞かず、PM に SendMessage で上げる (何の判断か / 現状 = head sha・ゲート結果・CI / 推奨と根拠)。PM は自分で確かめたうえでユーザに聞き、答えを driver に中継する。PM が中継したユーザの承認 (「CI と Codex が収束したらマージしてよい」のような条件付きの先承認を含む) は、ユーザの承認として扱う。先承認でもマージの前に driver は PM に報告し、PM が head・CI・Codex の評価を確かめてから進める。修正の範囲が承認時より広がる / finding を FP として却下する / CI が失敗する、のいずれかに当たれば先承認の対象外として PM 経由でユーザに戻す

## 変換精度テスト

2 つのコーパスで管理し、それぞれ `mise run accuracy` / `mise run accuracy-history` で実行する。

| コーパス | 目的 | コマンド |
|---|---|---|
| `engine/testcorpus/accuracy-corpus.toml` | 辞書 + Viterbi の素の変換品質 | `mise run accuracy` |
| `engine/testcorpus/accuracy-corpus-history.toml` | 学習履歴による改善の検証 | `mise run accuracy-history` |

### 運用ルール

- **skip 以外は全 pass を維持する**。fail があれば修正するか skip にする
- **skip には issue リンク必須**（理由なし skip 禁止）。幅の不一致を報告のみにする `width_issue` も同じく issue リンク必須（1 幅だけを名指しする。両幅の免除は top-1 そのものの免除なので skip + issue で扱う）
- skip ケースは定期的にレビューし、修正済みなら skip を外す
- **コスト・重み・reranker・辞書ソース・変換パス変更時**: 事前に両方の accuracy テストで現状確認し、PR に before/after の結果を貼る
- **変換精度バグの修正時**: regression カテゴリのケース追加を推奨
- ユーザ報告の変換ミスは積極的に追加。対応困難なものは skip + issue で管理
- **history コーパスの新規ケースには `baseline`（履歴なしの期待結果）を必ず付ける**。`[cases.window]` には `[cases.window.baseline]`（履歴なしの窓）を必ず付ける
- baseline がずれた場合は辞書・コスト変更を確認し baseline 値を更新する
