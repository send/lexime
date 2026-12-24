---
name: pre-push
description: Run the full lexime pre-push gate in one shot — fmt → verify (cargo + conditional accuracy/swift) → /simplify → /code-review → /lexime-review. Invoke BEFORE git push / gh pr create. Post-push Codex is a single-shot second opinion, so this gate carries the depth; skipping stages here is what turns into 37-commit review tails (PR #281).
user-invocable: true
---

# pre-push — one-shot pre-push gate

5 段を固定順で 1 invocation に束ねる。「どの段を忘れたか」を決定面から消すのが目的。post-push の Codex は single-shot なので、正しさ・設計の取り切りはこのゲートが主担 (判例: PR #281 — pre-push ゲート無しで push し、レビュー修正 37 コミットの tail を払った)。

## Hard rules

- **No skipping** — 全段 invoke する。唯一の例外は純 inert doc PR (typo / wording のみ、Stage 3-5 不要)。**review・enforcement tooling の編集 (`.claude/skills/**`, hooks) は inert ではない** — full gate を通す
- **No substitution** — `/lexime-review` は `/simplify` + `/code-review` の代替ではない。3 つとも走らせる
- **Fix → re-verify** — どの段でも編集が発生したら (コードに限らず corpus・辞書 TSV 等のデータ編集も) Stage 1 → 2 を**条件付きゲート込みで**再実行してから続行 (`/simplify` は auto-apply なので特に。データ編集は該当する accuracy ゲートの再実行が本体)
- 本 skill は **push の手前で止まる**。push / PR 作成は別途の授権アクション

## Stages (fixed order)

### Stage 1 — Format

```sh
mise run fmt   # lint が --check に使うのと同じ固定 rustfmt で整形する
```

### Stage 2 — Verify

**順序規則: screen-before-build**。build する mise task はすべて自前で先に screen を通す (mise.toml の `[tasks.screen]` に `depends` で依存。`mise run test-task-screen` が機械検査) ので、下の verify / 条件付き追加の mise task はどの順で回してもよい。screen を通らないのは **mise を経由しない素の cargo** だけ (msrv の `cargo +<toolchain> check`、手打ちの `cargo test -p` 等) — 依存変更 (CI で screen + audit が走る変更) がある場合はそれより**先に** mise task (`mise run test` など) を回す。cargo は依存の build.rs をコンパイル・実行するので、screen が拒否すべき build.rs を先に実行してはならない (CI の `screen` job ゲートと同じ不変条件)。

```sh
mise run test   # = screen → lint (CI と同じ固定 toolchain) → workspace tests。定義は mise.toml の [tasks.test] / [tasks.lint]
```

この worktree **自身の target** で走らせる。他 worktree の `CARGO_TARGET_DIR` を借りると clippy が誤って clean を返す (PR #327 で CI の lint だけが落ちた)

条件付き追加 (diff に該当パスがあれば必須):

条件付き追加 — **SSoT は `.github/workflows/ci.yml`**。diff の変更パスを `changes` filter に当てて「CI でどの job が走るか」を判定し、**走る job 全部**のローカル等価をここで先に走らせる。filter のパス内容も job 一覧もこの doc を正としない (書き写しは drift する — 本 PR の R2〜R4 レビューがその実証)。既知の job → ローカル等価対応 (**非網羅** — ci.yml にここに無い job を見つけたら実行 + この表に追補):

| CI job | ローカル等価 |
|---|---|
| lint / test-* | 上の基本 verify でカバー済み |
| accuracy | `mise run accuracy && mise run accuracy-history`。accuracy に影響する変更 (コスト・重み・reranker・辞書ソース・変換パス) なら before/after を記録し PR に貼る (CLAUDE.md §変換精度テスト) |
| swift | `mise run compile-swift && mise run test-swift` |
| read-pin | `mise run test-read-pin` (CI では無条件 job — diff を問わず毎回走らせる) |
| task-screen | `mise run test-task-screen` (CI では無条件 job — diff を問わず毎回走らせる) |
| lint-workflows | `mise run lint-workflows` (pin した jactionlint で `.github/workflows` を lint。初回は DL。CI では無条件 job — diff を問わず毎回走らせる) |
| actions-lock | `gh actions-lock --verify` (network 要。無ければ `--verify-local`)。workflow / composite action の `uses:` を触ったら `gh actions-lock` で `actions.lock` を再生成してから。CI では無条件 job — diff を問わず毎回走らせる |
| screen (テスト) | `mise run test-check-sources && mise run test-check-ghsa` (CI の screen job で走る source check / quarantine allowlist / GHSA check のテスト。CI では無条件 — diff を問わず毎回走らせる) |
| audit | `mise run audit` (CI の screen + audit job。`audit` は自前で先に screen を通す。GHSA 照会のためネットワークが要る) |
| msrv | `cd engine && cargo +<toolchain> check --workspace --locked` (`<toolchain>` は ci.yml の msrv job が指定する toolchain 値をそのまま使う — 正規化・別ソース参照をしない。未導入なら `rustup toolchain install <toolchain>`) |
| CodeQL / Analyze | ローカル等価なし — CI に委ねる |

### Stage 3 — `/simplify`

Quality-only pass (reuse / simplification / altitude)。auto-apply されるので、直後に Stage 1-2 を再実行。

### Stage 4 — `/code-review`

**Effort は blast radius 連動**:

- routine PR → `/code-review high` (broad coverage が floor — post-push loop はもう無い)
- 高 blast-radius (persistence / epoch・世代 / FFI 境界 / edge-dense subsystem / 大 diff) → `/code-review ultra`

fix する価値のある findings を適用。一般 PR-level review もこの段が担う (旧 `/review` は `/code-review` に統合済み — 別段として探さない)。

### Stage 5 — `/lexime-review`

プロジェクト固有 5 軸 design review (最終 design gate)。skip 判断はあちらの Skip-OK 表に従う。

## On completion

全段 green / addressed で push-ready。landing report (各段の結果 + skip した段とその理由) をまとめ、push / PR 作成の提案を user に出す (自律 push しない)。
