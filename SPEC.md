# Lexime 仕様書 (v2.0)

## 概要

Lexime は macOS 向けの軽量・高速な日本語予測入力システム。コンセプトは**思考の速度で日本語を書ける開発者向け IME** (Speed of Thought)。

## アーキテクチャ

```
┌──────────────────────────────────────────────────┐
│  macOS (InputMethodKit)                          │
│  ┌────────────────────────────────────────────┐  │
│  │  Swift: IME Frontend                       │  │
│  │  - AppContext (リソース初期化)              │  │
│  │  - LeximeInputController (イベント駆動)    │  │
│  │  - MarkedTextManager (インライン表示)       │  │
│  │  - CandidateManager (候補状態管理)          │  │
│  │  - CandidatePanel (候補ウィンドウ)          │  │
│  └─────────────┬──────────────────────────────┘  │
│                │ UniFFI (自動生成バインディング)   │
│  ┌─────────────▼──────────────────────────────┐  │
│  │  Rust: 変換エンジン (lex_engine)            │  │
│  │  ┌──────────────────────────────────────┐  │  │
│  │  │  api/ (UniFFI エクスポート層)         │  │  │
│  │  │  async_worker (候補非同期)            │  │  │
│  │  ├──────────────────────────────────────┤  │  │
│  │  │  lex-session (セッション状態機械)     │  │  │
│  │  ├──────────────────────────────────────┤  │  │
│  │  │  lex-core (計算エンジン)              │  │  │
│  │  │  romaji / candidates / converter /   │  │  │
│  │  │  dict / user_history / user_dict /   │  │  │
│  │  │  settings                             │  │  │
│  │  └──────────────────────────────────────┘  │  │
│  └────────────────────────────────────────────┘  │
└──────────────────────────────────────────────────┘
```

## コンポーネント詳細

### Swift Frontend

| ファイル | 役割 |
|---|---|
| `main.swift` | エントリポイント。AppContext 初期化、IMKServer 起動 |
| `AppContext.swift` | シングルトン: 辞書・接続行列・学習データ・ユーザー辞書の読み込み、LexEngine 管理 |
| `CustomConfig.swift` | settings.toml / romaji.toml の起動時の読み込みと、失敗・警告の報告 |
| `LeximeInputController.swift` | IMKInputController サブクラス。LexSession 保持、ポールタイマー管理、イベント実行、設定メニュー |
| `MarkedTextManager.swift` | インライン表示（未確定文字列、点線下線） |
| `CandidateManager.swift` | 候補リスト状態管理（surfaces, selectedIndex, generation counter） |
| `CandidatePanel.swift` | 候補ウィンドウ（NSPanel、ページネーション、VoiceOver） |
| `SettingsWindowController.swift` | 設定ウィンドウ管理（singleton、NSHostingView、activation policy 切替） |
| `SettingsView.swift` | SwiftUI 設定ルートビュー（TabView、developerMode 分岐、TOML エディタ） |
| `UserDictionaryView.swift` | ユーザ辞書 CRUD（List + Add/Remove、LexEngine FFI 呼び出し） |

Swift は純粋なイベント実行レイヤー。Rust から返る `LexEvent` の列を `applyEvents` ループで逐次適用する。

### Rust Engine（ワークスペース構成）

依存グラフ: `lex-engine → lex-session → lex-core`、`lex-cli → lex-core`

#### lex_engine (engine/src/) — UniFFI ラッパー

| モジュール | 内容 |
|---|---|
| `api/` | UniFFI エクスポート関数・型定義（engine, session, resources, types, user_dict） |
| `async_worker.rs` | 候補の非同期ワーカースレッド（mpsc, AtomicU64 staleness） |
| `lib.rs` | `pub use lex_core::*; pub use lex_session as session;` + `uniffi::setup_scaffolding!()` |

#### lex-core (engine/crates/lex-core/) — 計算エンジン

| モジュール | 内容 |
|---|---|
| `romaji/` | ローマ字→かな変換。Trie + TOML 設定対応（`default_romaji.toml`, 306 エントリ） |
| `candidates/` | 統一候補生成（Standard / Predictive） |
| `converter/` | Lattice 構築、Viterbi N-best、Reranker、Rewriter、CostFunction trait |
| `dict/` | `Dictionary` trait、`TrieDictionary`、`CompositeDictionary`、`ConnectionMatrix` |
| `user_history/` | ユニグラム・バイグラム学習、WAL、LXUD 形式 |
| `user_dict/` | ユーザー辞書、LXUW 形式 |
| `settings.rs` | 設定管理（`default_settings.toml`, OnceLock パターン） |
| `unicode.rs` | Unicode ユーティリティ（ひらがな・カタカナ判定、変換） |
| `numeric.rs` | 日本語数詞→数字変換（にじゅうさん → 23） |

#### lex-session (engine/crates/lex-session/) — セッション状態機械

| モジュール | 内容 |
|---|---|
| `key_handlers.rs` | キー入力処理（idle / composing 分岐） |
| `composing.rs` | 入力中状態管理（Composition の操作） |
| `commit.rs` | 確定操作 |
| `auto_commit.rs` | 自動確定ロジック（安定度トラッカー、ASCII グルーピング） |
| `candidate_gen.rs` | 候補生成ディスパッチ |
| `response.rs` | レスポンスビルダー（free functions） |
| `types/` | セッション型定義（SessionConfig）、Composition |

#### lex-cli (engine/crates/lex-cli/) — CLI ツール

| バイナリ | 内容 |
|---|---|
| `dictool` | 辞書操作 CLI（fetch / compile / compile-conn / merge / diff / info / check-units / user-dict / romaji-export / romaji-validate / settings-export / settings-validate） |
| `lextool` | 変換テスト CLI |

### 辞書データ

辞書は 3 ソースを `dictool compile` で 1 つの `lexime.dict` にまとめる。ファイル名は `lexime.dict` / `lexime.conn`。

- **ソース**: Mozc（system 辞書、pin 固定）・extras（lexime 同梱の curated 語彙）・symbols（lexime 同梱の記号）。lattice ソース（Mozc → extras）は同じ (reading, surface) で cost の小さい方を採ってマージする。symbols はこのマージに通さず後から足し、lattice ソースと同じ (reading, surface) を持つ行はビルドエラー（`--extra-source` の順序に依らない）
- **curated ソースの POS**: extras / symbols は行ごとに POS を id.def のタグ名（7 フィールド）で書き、ビルド時に pin の id.def から数値 id に解決する。タグはソースごとの許可タグの閉集合（extras: 名詞,一般 と 名詞,固有名詞 の 6 区分と、units ドメイン（SI 単位、全行 助数詞）の 名詞,接尾,助数詞（`units.tsv` はこのタグだけを許し、それ以外のドメイン（`unit-names.tsv` を含む）は助数詞を許さない。ドメインごとの許可タグはパーサが拒否する）、symbols: 記号,一般 / 記号,アルファベット（ギリシャ文字と SI 接頭辞単独）。SI 単位の cost は `C = c_ref + 順位`（c_ref = 同じ読みの日本語名のエントリのうち左右の id がともに単位と同じ助数詞のものがあればその cost（複数あれば最安）、無ければ全エントリの最安。順位 = 同じ読みの単位の並び）で、導出は `units.tsv` の冒頭と各読みのコメント。pin の Mozc に日本語名の無い 10 読み（ピコ秒・ペビバイト・キロビット・キロ / メガ / ギガ / テラビーピーエス・キロアンペア・テラワット・テラフロップス）の名は、units ドメインではなく語のドメイン `unit-names.tsv` の行で、POS は多数派の規則どおり 名詞,一般、cost は導出値（接頭辞なし単位の最安 + 同系の複合語の差の floor median。`dictool check-units` が辞書から再計算して突き合わせ、Mozc に同じ (読み, 表記) が現れても落ちる））に限り、集合外・id.def に無いタグ・id.def 無しはビルドエラー。extras の cost は必須の最終値で、compile の品詞による cost 補正（人名など、Mozc の取り込みの処理）は掛からない
- **辞書**: `TrieDictionary`（double-array trie + 文字列プール + エントリ表、マジック `LXDX`、版 5、約 49MB）。エントリごとに記号フラグ（symbols ソース由来か — ソースだけで判定し POS は見ない）を持つ。記号エントリの cost は同じ読みの TSV 行順の index（0, 1, 2, …）。版 5 以外のファイルは読まずエラー
- **接続行列**: バイナリ行列（マジック `LXCX`、i16 配列）。V3 フォーマットでは POS ロールメタデータ（`ContentWord` / `FunctionWord` / `Suffix` / `Prefix`）を埋め込み、文節グルーピングに使用
- POS ID ペアの遷移コストを O(1) で参照

### UniFFI バインディング

UniFFI proc-macro で Swift バインディングを自動生成。`generated/lex_engine.swift` + `lex_engineFFI.modulemap`。

**エクスポート型**:

| 型 | 種類 | 説明 |
|---|---|---|
| `LexEngine` | Object | 変換エンジン本体。セッション生成、ユーザー辞書操作 |
| `LexSession` | Object | 入力セッション。handle_key / commit / poll |
| `LexDictionary` | Object | 辞書リソース（open / open_with_user_dict） |
| `LexConnection` | Object | 接続行列 |
| `LexUserHistory` | Object | 学習履歴（WAL 付き、`clear()` で全消去、`open_report()` / `durability_issues()` で復旧・耐久性の状態を報告） |
| `LexUserDictionary` | Object | ユーザー辞書 |
| `LexKeyResponse` | Record | キー入力レスポンス（consumed + events） |
| `LexEvent` | Enum | イベント（下記参照） |
| `LexDictEntry` | Record | 辞書エントリ |
| `LexUserWord` | Record | ユーザー辞書ワード |

**LexEvent enum**:

| バリアント | 説明 |
|---|---|
| `Commit { text }` | テキスト確定 |
| `SetMarkedText { text }` | マークドテキスト設定（空文字列でクリア） |
| `ShowCandidates { surfaces, selected }` | 候補パネル表示 |
| `HideCandidates` | 候補パネル非表示 |
| `SwitchToAbc` | システム ABC 入力ソースに切替 |

**トップレベル関数**:

| 関数 | 説明 |
|---|---|
| `engine_version()` | バージョン文字列 |
| `romaji_lookup(romaji)` | ローマ字 Trie 照合（None / Prefix / Exact / ExactAndPrefix） |
| `romaji_convert(kana, pending, force)` | ローマ字→かな変換 |
| `romaji_load_config(path)` | カスタムローマ字設定読み込み |
| `romaji_load_warnings()` | 読み込んだ romaji.toml のうち読まれなかったキー（`settings_load_warnings` と同じ形。読み込みに成功した後にだけ呼ぶ） |
| `romaji_default_config()` | 埋め込みデフォルトローマ字 TOML 取得 |
| `settings_load_config(path)` | カスタム設定読み込み |
| `settings_load_warnings()` | 読み込んだ settings.toml のうち書かれたとおりには効かない項目（読み込みに成功した後にだけ呼ぶ） |
| `settings_default_config()` | 埋め込みデフォルト設定 TOML 取得 |
| `keymap_get(key_code, has_shift)` | キーリマップ照合（`Option<String>`） |
| `trace_init(log_dir)` | 構造化ログ初期化 |

**LexSession メソッド**:

| メソッド | 説明 |
|---|---|
| `handle_key(event)` | キー入力処理（`LexKeyEvent`）→ `LexKeyResponse` |
| `commit()` | 現在の入力を確定（選択候補に解決 + 学習記録）→ `LexKeyResponse` |
| `settle_unconfirmed(displayed)` | 非自発的な composition の終了（フォーカス喪失等）。**呼び出し側が渡した表示中テキストを確定し、学習しない** → `LexKeyResponse`（§不変条件） |
| `is_composing()` | 入力中かどうか |
| `set_defer_candidates(enabled)` | 非同期候補生成の有効化 |
| `set_conversion_mode(mode)` | 変換モード切替（LexConversionMode enum） |
| `set_abc_passthrough(enabled)` | ABC パススルー設定 |
| `shutdown()` | AsyncWorker スレッドを即時停止 |

**LexSessionEvents** (foreign callback interface):

| メソッド | 説明 |
|---|---|
| `on_async_response(response)` | 非同期候補結果を `LexKeyResponse` として受信（Worker スレッドから呼ばれる） |

## 入力モデル

### 状態遷移

```
idle ──(ローマ字入力/句読点)──→ composing ──(Enter/Tab=確定)──→ idle
  │                               │
  └──────(トリガーキー)──────────┬─┘  ※ composing からは先に確定する
                                 ↓
                              snippet ──(Enter/Space=展開, Escape=取消)──→ idle
```

`is_composing()` は composing と snippet の**和**を返す（どちらもインライン表示を持つ状態）。

Escape は composing に**留まる**（IMKit が後続で `commitComposition` を呼ぶ確定経路のため）。
snippet 状態の Escape だけはピッカーを畳んで idle に戻る。この 2 つの違いは
proptest の invariant 3 / 3b で固定している。

### 各状態でのキー操作

**idle**

| キー | 動作 |
|---|---|
| ローマ字 | composing へ遷移 |
| Shift+英字 | 大文字のまま composing へ遷移（ローマ字変換しない） |
| 句読点（`,` `.` 等） | 全角句読点で composing へ遷移 |
| Tab | パススルー（消費しない） |
| 英数キー | ABC パススルーモードに入る |

**composing**

| キー | 動作 |
|---|---|
| ローマ字 | かな追加、候補更新（ひらがなをインライン表示） |
| Shift+英字 | 大文字のまま composedKana に追加（auto-commit 抑制、連続英字は一塊） |
| z + `h/j/k/l/.,/-/[/]` | Mozc 互換 z-sequence（矢印・記号）を入力 |
| Space / ↓ | 次の候補を選択（初回 Space は index 1 から開始） |
| ↑ | 前の候補を選択 |
| Enter | 表示中の候補を確定（変換結果 + 学習記録） |
| Tab | 確定 |
| Backspace | 1 文字削除（空になれば idle へ） |
| Fn+Delete | 選択中の候補の学習履歴を削除し、候補リストから除外 |
| Escape | ひらがなで確定（IMKit が commitComposition を呼ぶため） |
| 句読点 | 現在の変換を確定し、句読点を直接挿入 |
| その他の文字 | composedKana に追加（Backspace で削除可能） |

**snippet**

トリガーキー（`settings.toml` `[snippets] trigger`、デフォルト `ctrl+shift+/`）で入る。composing 中なら先に確定してから入る。トリガーは ABC パススルーの判定より**先に**ディスパッチされるので、英数モード中でもピッカーが開く。定義は `~/Library/Application Support/Lexime/snippets.toml`（`key = "body"` のフラット形式、Swift が I/O と TOML パースを担当し Rust が変数参照を検証する）。

提示できるスニペットが 1 件も無いときは snippet 状態に入らず、トリガーキーは**消費せずアプリに渡す**（IME にバインドが無いのと同じ扱い）。composing 中なら先に確定してから渡す（`ModifiedKey` と同じ形）。該当するのは: ファイル無し / エントリ 0 件 / 全エントリの body が空 / 起動時に設定エラーで読み込めなかった（空 key・重複 key・未定義変数）。

**再読み込みの失敗は挙動が違う**: 一度読めた後に `snippets.toml` が壊れた場合、`ConfigStore.reloadSnippets()` は代入前に throw するので **直前に読めた store がそのまま残り**、ピッカーは従来どおり開く。タイプミス 1 つで動いていた機能を止めないための意図的な非対称であり（起動時は「保持すべき正しい store」が存在しない、という違い）、エラーは呼び出し元に伝播する。

| キー | 動作 |
|---|---|
| 文字 | フィルタに追加（ローマ字変換しない）。前方一致で候補を絞る |
| Backspace | フィルタを 1 文字削除（空フィルタなら取消して idle へ） |
| Enter / Space | 選択中のスニペットを展開して確定（変数展開後の body を挿入） |
| ↓ / ↑ | 候補選択（巡回） |
| Escape | 取消して idle へ |
| 英数キー / かなキー | 取消してモード切替を適用 |
| その他 | 取消してキーをパススルー |

### 不変条件（marked text と session の同期）

`fix/snippet-enter-leak` (#293) 由来。Chromium/Electron は marked text の有無で `KeyboardEvent.isComposing` を決めるため、**session が composing のまま host の marked text が消えると、確定キーが IME に消費されると同時に web ページにも届く**（チャットアプリなら送信されてしまう）。したがって:

- **composing を続ける response は、host の marked text を残さなければならない**。host が marked text を失う経路は 3 つあり、いずれも session 全体の不変条件（呼び出し箇所ごとの約束ではない）なので、`InputSession::debug_assert_response_contract` が response を返す 4 つの公開入口（`handle_key` / `commit` / `settle_unconfirmed` / `receive_candidates`）でまとめて検査する: ①空の marked text を明示的に出す ②`commit` を出して marked text を出し直さない（`insertText` も marked セッションを終わらせ、`marked: None` は「そのまま」の意味なので誰も開き直さない）③空の `commit`（②の何も挿入しない版）
- **検査の範囲**: 上記は per-response で見える形だけ。「数 response 後にまだ composing か」は `marked: None` が前の値を引き継ぐため累積的で、proptest 側の `HostMarked` モデルが担当する。また `debug_assert` なので出荷ビルド（`--release`）では落ちる — 構造的保証は下の各条項が担い、これは回帰検出器
- snippet 状態のインライン表示は**常に非空**。フィルタが空のときは選択中スニペットの key を表示する。key が空になり得ないことは `SnippetStore::new` が構造的に保証し、body が空に展開されるエントリは `prefix_search` が落とす（`$date` 系は時刻依存なので、構築時の判定は陳腐化しうる。落とされた key は `LexSnippetStore::unusable_keys()` で取得でき、Swift 側が再読み込み時に報告する。engine の `tracing` 出力は出荷ビルドに乗らないので、診断はログではなく FFI 経由で返す）。提示できるエントリが 0 件のときは snippet 状態に入らない
- ブラウズは開始時の store スナップショットに対するトランザクション。ブラウズ中の `snippetsDidReload` は進行中のピッカーに影響しない。ただし空になった store でトリガーを再度押すとブラウズは畳まれる（提示できるものが無いため）
- **フォーカス喪失時の settle**（#298。以前は「未モデル」として保留していたが、実測の結果**到達可能**だった）: `deactivateServer` はホストが marked セッションを畳むことを意味するので、session を composing のまま残してはならない。IMKit は先に `commitComposition` を送るとは限らない（2026-08-01 実測: 未確定のままフォーカスを移す操作で `deactivateServer` が composing のまま届き、その大半で `commitComposition` は最後まで来なかった。指標は `activateServer` 時点で composing が残っていた回数で、同等の操作列で修正前 4 回 → 修正後 0 回）。したがって **settle と表示クリアは 1 つの teardown** として `SessionCoordinator.deactivate(client:)` が担う — 分かれていたから乖離した。（この teardown は再入時に delivery の完了まで**遅延**し得るが、遅延しても 2 つは必ず同じ teardown の中で連続して走る。下の「再入するホストへの防御」を参照）
  - **settle は無条件、delivery は best-effort**。テキストを挿入する先（`lastClient`、無ければ IMKit が渡す sender）が無くても、session を composing のまま残す理由にはならない。`settle_unconfirmed()` は挿入先の有無に関係なく状態を Idle にする（Composing は確定して reset、Snippet ブラウズは cancel）
  - **settle は `commit()` ではなく `settle_unconfirmed()`**。フォーカス喪失は受容ではないので、自発的 commit の 2 つの副作用を持ち込んではならない: ①選択候補への解決 — 入力中のマークドテキストは navigate するまで**読み**なので、`commit()` で確定するとアプリを切り替えただけでユーザーが見ていない変換が文書に入る ②学習の記録 — 非自発的な操作を受容として扱うと top-1 が非シグナルで訓練され、1発目精度が劣化する。`settle_unconfirmed()` は**表示していたものをそのまま確定**し、履歴を書かない。**「書かない」が最終解答かは未決（#310 で追跡）**: navigate 済みの状態でフォーカスを失うと、ユーザーが選んだサーフェスが文書に入る一方で学習は残らないため、同じ読みは次回も同じ順位から始まる。現状は「非自発的操作で top-1 を訓練しない」側に倒した安全側の既定であって、測定で裏を取った選択ではない
  - **「表示していたもの」は engine が持たない。呼び出し側が渡す**。engine は marked text を *emit* するが、それが画面に届いたかは FFI 境界の向こう・別スレッドで決まる（`receive_candidates` は worker で走り、その response は UI スレッドにキューされてそこで落ち得る）。engine 内にコピーを置くと**観測できない状態の影**になる。実際 2 回失敗した: ①選択状態から推論 → 再描画で陳腐化 ②emit 時点で記録 → 配送前に先走る。`SessionCoordinator.currentDisplay` は `setMarkedText` 呼び出しと同じ場所で書かれるので、これが正解。engine は session の意味論（学習せず確定、Idle 復帰）だけを持ち、表示は入力として受け取る
  - settle は渡された文字列を**そのまま**確定する — prefix の再結合も `flush()` も行わない（pending の `n` を `ん` に変えると画面に無かった文字を入れることになる）。proptest invariant 10 が `HostMarked` モデルの値をそのまま渡して「表示していたものと確定されたものが一致する」ことを固定する（`Action::SettleUnconfirmed` を持つのは `arb_action_with_snippets` だけなので、実際に走るのは `session_invariants_with_snippets`）。**この invariant が潰せるのは engine 側での「再導出」まで** — 選択状態からの推論や `flush()` の再適用は model 値とずれて落ちる。「emit 時点で記録」は潰せない: driver は全 response を無条件に `HostMarked` へ適用するので emit と配送が構造上一致してしまい、それこそが実機で崩れる前提だからである。そちらを塞いでいるのは「引数として受け取る」という形そのもの
  - **再入するホストへの防御**: client コールバック（`insertText`）が同期的に `deactivateServer` を再入し得る。epoch watermark は*別途キューされた* response しか弾けないので、実行中の delivery には効かない。
    - **response は 1 つの host 遷移の不可分な記述**である。auto-commit の `.commit` + `.setMarkedText` は「marked を A から B へ移す」1 手であり、両方揃って初めて host は一貫した状態になる。その途中（`insertText` の中）で settle すると、engine には remainder があり host には prefix だけが渡った、**存在しなかった状態**に対して確定することになる
    - したがって **teardown は delivery の完了まで遅延する**（`SessionCoordinator.isApplyingEvents` / `pendingTeardown`）。途中で気づいて残りを捨てる方式は、remainder が挿入も再 marked もされずに消える
    - **teardown は 2 層にまたがる**（coordinator の settle/表示/パネル と、controller の `super.deactivateServer`）。遅延は**両方**に効かなければならない — coordinator 側だけ遅らせると、残りの `.setMarkedText` が既に畳まれた host に届いて落ちる。`deactivate(client:completion:)` の completion が controller 側の後半を同じ順序で走らせる（completion は強参照で保持する: フォーカス喪失は IMKit が controller を解放し得るタイミングそのもので、weak だと遅延の目的である後半が黙って飛ぶ）
    - **1 回のフォーカス喪失 = 1 回の teardown**。再入は「予約済み/実行中の teardown」に畳み込む（`isApplyingEvents` / `isTearingDown` / `pendingTeardown`）。窓は 2 つある — response の delivery 中と、**teardown 自身の settle が出す `insertText` の中** — ので、片方だけ塞ぐと `super.deactivateServer` が 1 回のフォーカス喪失で 2 回走る。畳み込みは completion を落とさない: continuation を持たない再入が既に予約済みのものを上書きすると、その後半（`super.deactivateServer`）が黙って消える。slot は最初の非 nil を残す（呼び出し側が必ず渡す、という慣習に依存させない）
    - あわせて `applyEvents` は **client を呼ぶ前に `currentDisplay` を更新する**（`.setMarkedText` は元からこの順、`.commit` を揃えた）。`insertText` の中でホストが `composedString(_:)` / `originalString(_:)` を同期的に読み返し、これらは `currentDisplay` で答えるため、確定前の composition を残すと「今まさに挿入した文字列がまだ composing」と報告することになる（teardown 自体はもう遅延されるので、この窓を見るのは settle ではなくホスト側の読み手）
  - **未モデルのまま残る半分（`activateServer` 側、未解決）**: 上記が塞ぐのは `deactivateServer` が届く経路だけ。IMKit がそれを**飛ばす**と session は composing のまま `resetDisplay()` に到達し、ここは設計上 settle しない（確定すると前の文書のテキストが、いまフォーカスを得たクライアントに入る）。`clearDisplay()` の `assert` が唯一の検出だが `-O` で消えるので、**出荷ビルドにはこの経路の構造も検出も無い**。派生する具体的な損失が 1 つある: この経路を通ると `currentDisplay` だけが nil になり session は composing のまま残るので、次に本物の `deactivateServer` が来たとき settle は「表示していたもの」を空と受け取り、**何も確定せずに Idle へ戻す**（`commit_displayed` は空文字列に対して commit を出さない）。ユーザーが打った文字列が痕跡なく消える。空を確定するのは設計通り（画面に無かったものを入れない）で、直すべきはこの gap の側
  - **遅れて届く `commitComposition` は fence しない**（#319、2026-09-27 実測）: `commitComposition` は、それを発行した activation と対応づけられていない（IMKit は callback に世代を載せないので、世代カウンタには照合相手が無い）。それでも fence しないのは、遅れた commit を正しい commit と見分ける判別子が無いため（`sender` の照合は構造上常に真になり、世代には照合相手が無い）。観測された遅れはすべて Idle に落ちて何も確定せず、害の出る並びは未観測の残る瑕疵として下に記録する:
    - **controller とクライアントは 1:1**: lifecycle callback で `sender` ≠ `self.client()` だったのは 499 件中 0 件（`init` は除く — そこに渡る `client:` は `self.client()` とは別のオブジェクトだった）。同一クライアントの再 activation でも controller・クライアントオブジェクトは使い回されるので、`sender` の照合は構造上常に真になる。`uniqueClientIdentifierString()` は同じオブジェクトでも呼ぶたびに別の UUID を返すので識別子にならない
    - **遅れて届く形は 2 つで、どちらもこの settle により何も確定しない**（`SessionCoordinator.commit(client:)` は冒頭の `isComposing` guard で Idle の session には engine を呼ばない。engine 側でも Idle の `commit()` は event を 1 つも出さず学習もしない — `commit_after_settle_emits_nothing` が固定）: ①`deactivateServer` の 0.7〜4.4ms 後に同じ controller に届く commit — session は settle 済みで Idle ②Electron / WezTerm で、同じ controller に `activateServer → commitComposition → deactivateServer` が並ぶ短い activation（activate から commit まで 1.4〜11.4ms。アプリを離れるときにも、アプリ内のフォーカス移動でも出る）— その短い activation の中は打鍵 0、composing なし
    - **害の出る並びは観測されていないが、否定もできていない**。害が出るのは、同じ controller で deactivate の後に遅れて届く commit より先に、再 activation 側で打鍵が composition を始めた場合。activation していない controller への打鍵は 235 件中 0 件だが、危ない打鍵は再 activation した controller に届くので決め手にならない。実際、20ms 未満の再 activation 4 件（Firefox ×3、Claude desktop ×1）はアプリ内のフォーカス移動で、ユーザーはそのまま打ち続けており、Claude の 1 件では `deactivateServer` の 2.4ms 後に打鍵が届いた。ただしこれらでは commit が deactivate の*前*に来ており、deactivate の後に遅れて届いた ① は TextEdit だけ（次の activation は 377〜394ms 後）だった。材料はそれぞれ観測されたが、同じホストで害の出る順に揃ったことはない。揃うホストがあれば新しい composition が確定されるが（session は composing に戻っているので guard も通す）、判別子が無いので fence できず、残る瑕疵として記録する。「activation 中でなければ捨てる」案も、弾けるのは元から何も確定しない ① だけでこの並びは通すので採らない
    - `setValue` の roman 経路も同じ 1:1 に従い、settle 済みの controller で何も起きない理由も同じ guard。英数キーは `handle()` が `.switchToDirectInput` として消費するため、この経路は計測では踏んでいない
    - **前提**: 以上は後続の run loop で届く callback の話で、計測された遅れはすべてこの形だった。teardown が遅延中（`pendingTeardown`）に `insertText` の中から `commitComposition` が同期的に再入すると、session はまだ composing なので自発的な commit として選択サーフェスを確定・学習する。この再入は観測されていない
    - **① は deactivate 済みの coordinator の `lastClient` を張り直さない**（guard が engine より手前で返すため。`TestSessionCoordinator` が固定: Idle の `commit(client:)` は engine を呼ばず、その後の async response も書き込み先を持たない）。guard が落とす Idle の epoch 前進に依存するものは無い — in-flight の async は settle の bump で既に Rust 側が拒否し（`receive_candidates` は epoch 不一致でも非 Composing でも捨てる）、Idle の間は async request が発行されず、Swift の watermark は session を Idle にした response（settle・確定キー・commit）の適用で上がっている。判定と `commit()` の間の競合も害を生まない: Idle を抜けるのは main thread の打鍵だけで（async 側は composing 中にしか受理されない）、逆向き（composing と判定した直後に async の auto-commit が Idle にする — 現状到達不能）は guard 以前と同じ Idle の `commit()` に落ちるだけ

- **表示と確定の不一致（未解決、#309 で追跡）**: マークドテキストは読みを表示する一方、`commit` は選択サーフェスに解決する（§各状態でのキー操作 の composing 表: Space/↑↓ で navigate するまで表示は かな のまま）。この不一致は**両系統のホストで見えるが、見え方が違う**:
  - ネイティブホスト（TextEdit 等）: こちらの `insertText` が効くので、画面で かな を見ていたユーザーの文書に**選んでいないサーフェス**が入る
  - Chromium / Electron 系: blur で**自前の composition を確定する**ため、残るのは表示していた読みで、こちらの `insertText` は視覚的に効かない

  2026-08-01 **実測**（`commit()` で settle していた時点のビルド、`deactivateServer` 経路で計測）: こちらは 8/8 で選択サーフェスを commit していたが、Slack の文書に残ったのは読みだった。`insertText` が視覚的に効かない以上、settle の追加でこれらのホストの見え方は変わっていない（settle 以前は commit 自体を発行していなかった）。その後 settle は `settle_unconfirmed()` に置き換わり、表示していた読みをそのまま確定するようになった — したがって**この経路に限れば両系統のホストの結果は一致する**。これは上の実測から導いた**演繹であって再測定ではない**（ネイティブ側が読みを入れることは engine 側のテストで固定済み、Chromium 側は元から `insertText` が視覚的に効かない）

**キーリマップ（settings.toml `[keymap]`）**

| key_code | 通常 | Shift |
|---|---|---|
| 10 | `]` | `}` |
| 93 | `\` | `\|` |

keymap に登録されたキーはリマップ後のテキストとして処理される。値が空文字のとき、その側は**リマップ無し**として扱う（空文字を挿入すると host の marked セッションだけ終わってしまうため。§不変条件の ③）。ファイルは有効なまま読み込まれ、`dictool settings-validate` が該当エントリを WARN として表示する。

TOML テーブルは**文字列**キーなので `10` / `010` / `"+10"` は同じ key_code を指す別エントリになる。1 つの key_code が解決するエントリは 1 つだけで、**キー文字列の辞書順で最小のものが勝つ**（起動ごとに変わらない）。負けたエントリの値は照合に使われない — 勝ったエントリの側が空文字なら、その側はリマップ無しのままで、負けたエントリが代わりを供給することはない（ただし妥当性検査は全エントリに適用される。key_code として解釈できない / 要素数が 2 でないエントリは、勝敗に関わらずファイル全体を reject する。空文字を許すのは「値が空」であって「壊れたファイル」ではない）。この解決は `parse_keymap` の 1 パスで行われ、`keymap_get` が読む map と WARN の両方をそこで作る（照合と診断が別々に導出して食い違わないようにするため）。

WARN は `settings_load_warnings` で FFI を渡り、設定読み込み成功後に frontend が報告する（`dictool settings-validate` と、`--settings` / `--app-dir` で設定を読む lextool でも同じ内容が出る）。engine の `tracing` は出荷ビルドに届かないため、ログのみの診断はサイレント失敗になる。
かなモードではリマップ後のテキストがローマ字 trie・通常入力パスを経由する（例: `]` → `」`）。
trie にマッチしない文字（例: `\`）は直接確定。ABC モードでは常に直接確定。
`settings.toml` の `[keymap]` セクションで追加・変更可能。

### ローマ字変換

Rust engine 内の Trie（HashMap ベース）で 306 のマッピングをサポート（`default_romaji.toml`、`include_str!` で埋め込み）:

- 基本五十音、濁音・半濁音、拗音
- 小書き（`xa`/`la` 系）
- 拡張（`fa`, `va`, `tsa` 等）
- 特殊（`wi`→ゐ、`we`→ゑ、`nn`/`n'`/`xn`→ん、`-`→ー）
- z-sequences（Mozc 互換）: `zh`→←、`zj`→↓、`zk`→↑、`zl`→→、`z.`→…、`z,`→‥、`z/`→・、`z-`→〜、`z[`→『、`z]`→』
- 促音: 子音連打を自動検出（`kk`→っ+k）
- 撥音: `n` + 非母音・非 n・非 y → ん
- ラテン子音＋かな母音のコラプス: composedKana 内の `[latin][あいうえお]` パターンを trie で再検索して合成（例: `kあ`→`か`、`shあ`→`しゃ`）

カスタムローマ字テーブル: `~/Library/Application Support/Lexime/romaji.toml`（完全置換、マージなし）。`mise run romaji-export` でデフォルトをエクスポート可能。

### 候補生成

#### Standard モード

composing 中、キーストロークごとに候補を生成し、以下の順序で統合する:

1. **Viterbi N-best** — N-best 変換候補（#1 はリアルタイム表示用）。読み全体の記号エントリ（同梱 symbols 由来、lattice の外）は後処理の記号の配置でこの段に入る（Mozc の位置規則で既定 #4、1 文字漢字・かなの候補は飛ばし、列が短ければ末尾。n 本目の model path より後ろなら段 5 の辞書 lookup に出る）
2. **学習済みサーフェス** — ユーザーが過去に確定した変換をブースト降順で注入（N-best に含まれない場合のみ）
3. **ひらがな** — 元のかな（学習ブーストがあれば上位に移動）
4. **予測候補** — `predict_ranked` による prefix search。記号エントリ（同梱 symbols 由来）は、履歴がその (読み, 記号) を学習済みの時だけ出る（未学習の記号は予測に出ない。除外は sort / dedup / truncate の前）
5. **辞書 lookup** — 全読み候補。並びは語 (cost 順) → 記号 (行順)（学習履歴で並び替え）

予測（4.）・辞書 lookup（5.、完全一致）と Predictive モードのバイグラム連結は rerank / コスト差 admission を通らない（Viterbi の形成規則・script 価格も掛からない。読み全体の Latin 単位 — 単独の `ppm` 等 — はこれらの段に載る）。

重複は engine 内で排除する。句読点入力時は代替候補（`。`→`．`/`.` 等）を生成する。
マークドテキストにはひらがな（入力中のかな + pending romaji）をリアルタイム表示し、Space / ↑↓ で候補に切り替えると選択サーフェスを表示する。

#### Predictive モード

Viterbi N-best をベースに、学習バイグラムを連鎖させた予測候補を生成する:

1. Viterbi N-best で変換候補を取得（コスト差 admission の後の経路。落ちた経路からはチェーンを作らない）
2. 各候補の末尾セグメントから `bigram_successors` でバイグラム後続を探索
3. サイクル検出（`HashSet` で訪問済みサーフェスを追跡）付きで最大チェーン長まで連鎖
4. 重複排除後に統合

非同期候補生成（`defer_candidates`）と組み合わせて使用する。

### 変換モード

`ConversionMode` enum で Standard / Predictive を切り替える。

| | Standard | Predictive |
|---|---|---|
| 候補生成 | standard | predictive (bigram chaining) |
| Tab の動作 | 確定 | 確定 |
| 自動確定 | 有効 | 無効 |

- 設定 UI（開発者タブ）で切替。変更後は Lexime の再起動が必要
- UserDefaults `conversionMode` で永続化（0=Standard, 1=Predictive）

## 変換パイプライン

```
ローマ字入力
  → ひらがな (lex-core/romaji)
  → 統一候補生成 (lex-core/candidates)
    → ラティス構築 (common_prefix_search + 1文字フォールバック。ノードごとに surface のフラグ pure_latin / typed_digit)
    → Viterbi N-best 探索 (形成規則: Latin 単位は入力した数字の直後だけ)
    → Reranker (特徴量。形成された Latin 単位の script 価格は katakana_penalty)
    → 表記ゆれ・かな救済 (ひらがな / 部分ひらがな / 漢字、学習前)
    → 記号の配置 (読み全体の記号エントリを Mozc の位置規則で挿入、直前の候補の価格を写す)
    → 学習ブースト (history rerank。#1 の選び方は §ブースト計算)
    → コスト差 admission (履歴前 #1 + max(max_cost_gap, 4000)。#1 / この読みで確定したことのある表記 / かな / 記号は常に残る)
    → n 本に絞る (model 価格の経路だけを数える)
    → Rewriters (数字 / カタカナ)
    → 文節グルーピング (自立語 + 付属語)
    → 学習済みサーフェス注入 + 予測候補 + 辞書 lookup の統合・重複排除
  → 候補表示 (CandidatePanel)
```

### ラティス構築

- `Dictionary::common_prefix_search` で辞書の Trie を効率的に走査
- 各位置から始まる全てのエントリをノードとして追加
- 記号エントリ（辞書の記号フラグが立つもの）はノードにしない
- **接続性保証**: 1 文字マッチがない位置にはコスト 10,000 の未知語フォールバックを追加。記号エントリは 1 文字マッチに数えない（記号エントリが無いのと同じ連結性）
- **surface のフラグ**: ノードを積む時（`Lattice::extend` で足すノードを含む）に surface から 2 つのフラグを 1 回だけ計算して持つ（接続行列は見ない）。`pure_latin` = ASCII 英字を含み日本語の文字（ひらがな・カタカナ・漢字）を含まない（`s` `μs` `kB` `°C` `ft` `mol%`。`%` `℃` `km先` `kバイト` は偽）。`typed_digit`（入力数字ノード）= 読み = 表記 = ASCII 数字 1 字 — 入力に打った数字の 1 文字フォールバック（`3`）。辞書の読みはかななので、Mozc の `さん`→`3` は入力数字ではない。複数桁 `512` は 1 文字ずつのフォールバックなので、直前は最後の `2`

### Viterbi N-best 探索 + 後処理

- 累積コストに i64 を使用（i16 オーバーフロー回避）
- 前方パス: ノードごとに top-K コスト/バックポインタを保持
- **形成規則（Latin 単位）**: Latin 単位 = 左 POS が助数詞（接続行列の role）かつ `pure_latin` のノード（`s` `μs` `ft` `ppm`。日本語を含む混在表記 `km先` は対象外）。Latin 単位へは、前任が入力数字ノードのときだけ遷移する（BOS を含むそれ以外からは遷移が無い — コストではなく経路を作らない）。判定は正準の述語 `latin_unit::latin_unit_admissible(prev_typed_digit, is_latin_unit)`（前任の `typed_digit`、BOS は偽）1 つで、`is_latin_unit`（接続行列 None の扱いの 1 箇所）の結果を受け、`viterbi_nbest`（BOS 初期化と前方パス。1-best は n = 1 の N-best）と resegment の新しい 2 つの隣接（前セグメント → 左ノード、左ノード → 右ノード。resegment の前任はセグメントなので、その `typed_digit` を同じ関数で surface から計算する）が呼ぶ。接続行列は `CostFunction::conn()` から引く（必須。行列を持たない cost function は None を返し、規則は効かない）。接続行列が無いと何も Latin 単位にならず、規則は効かない（この節の Latin 単位の規則すべて — script 価格・NumericRewriter — も同じ）。ビルド時の不変条件: 助数詞 POS・純 Latin 表記・読み 1 字の lattice 行は `dictool compile` が拒む（compile は id.def を必須とし、無ければエラーなので検査は常に走る。1 字読みのノードがあると未知語フォールバックが省かれるが、Latin 単位は入力数字の直後しか入れず、経路が途切れ得るため。記号行は lattice の外なので対象外）
- N-best: 同一サーフェスの重複排除後、上位 N パスを出力
- **Reranker**: Viterbi で over-generate（母集団は `population(n, h)` = `max(3n, 床)` の 1 箇所で、床は履歴なし 10・履歴あり n = 1 で 30・n ≥ 2 で 50。1-best は n = 1 の N-best そのもの（経路 1 本）で 10 / 30、既定の候補列（n = 20）は 60。explain と道具の n = 1 も同じ母集団を使う）し、特徴量を足して再ランキング。特徴量のうち script 価格（セグメントごと、group 前の lattice ノード単位）は、Latin を含むセグメントが `latin_penalty`、全カタカナが `katakana_penalty`、漢字かな混じり・漢字のみが負のボーナス、それ以外 0。ただし入力数字の直後に形成された Latin 単位はカタカナと同じ `katakana_penalty` — 非 Latin の script 価格の最大値なので（validate は全値を非負に制限）、どの設定でも `3`+単位 は script で `3`+日本語名 より安くならない。直前が入力数字でない Latin 単位（形成規則の漏れ）は `latin_penalty` に倒し、`latin_unit_unformed` として数える（explain が `after_rerank` で記録。0 でなければ bug）。rerank は経路を落とさない（価格を付けて並べるだけ）。postprocess で候補を選別する段は admission と n 本の切り（`model_budget_end`）だけ（Predictive モードは、その後に句チェーンを足した列を `max_results` で切る）。かな読みそのままの経路（identity）も rerank では落ちない
- **価格の出どころ**: 各経路は `origin`（分節を作った段）と `priced_by`（価格を付けた段）を持つ。価格は 4 種類: *model*（Viterbi / resegment + rerank 特徴量）、*提示*（表記ゆれ。下記）、*方針*（かな救済・数字・カタカナ — lattice で表せない surface）、*写し*（記号 — 位置を保つために直前の候補の価格を写したもの。価格として判定しない、下記）。同じ surface が複数の段から来たら安い方の価格を採り（`priced_by` はその持ち主。ただしかな救済の surface は、方針・提示のどちらが値付けしても `HiraganaVariant` のまま — #263 の免除の目印。model 価格は model のまま）、分節は lattice 側（無ければ細かい方）を残す。学習は per-segment 分節で記録されるため（#271）。これは Model 段の提示・救済の規則で、数詞複合語は既存経路以下の価格なら複合語の経路（1 分節）をそのまま残す — boost と学習の記録が母集団に依らない（#393）
- **表記ゆれ・かな救済**（`RewriteStage::Model`、履歴前に走る。index 0 は動かさない。n = 1 で学習が空のときは index 0 に届かないので省く — 出力は同じ）。段の全 rewriter が段に入ってきたリストから生成し、挿入はその後にまとめて行う（rewriter は互いの出力を見ない）
  - `HiraganaVariantRewriter` — best の漢字分節をすべてかなにした候補（かな救済 #263、best + 4000）
  - `PartialHiraganaRewriter` — 漢字分節を持つ上位 5 本の複数分節 model 経路について、漢字分節を 1 つかなにした提示。分節は同じ span・同じ語クラス（接続行列の role）の lattice かなノード（無ければ漢字ノードを読みのまま、上限価格で）。かなは常に正しい表記なので gap の上限なし
  - `KanjiVariantRewriter` — 上位 5 本の複数分節 model 経路の 2 文字以上のかな分節を、同じ span ちょうど・同じ語クラス（role。助詞を名詞に置き換えない）の漢字ノードのうち Viterbi（辞書 + 接続コスト）が最も安く値付けする 1 つに置換した提示（`ください` → `下さい`）。同値は lattice 順（= 辞書順）の先頭。Viterbi 上の増分が 6000 を超える置換は出さない
  - 提示価格 = rerank がその分節列に付ける価格を `[源, 源 + 2000]` に収めたもの。源より安くならない（学習の並べ替えで #1 を奪わない）、辞書が大きく高く値付けする表記（補助動詞・形式名詞の漢字）でも源のそばに出る。価格は源と自身の分節だけで決まり、母集団に依らない（同じ surface が母集団に実経路として在れば、そこでは model 価格）。同価格なら源の後ろに並ぶ（Override 段は逆に段の入力の同価格の前 — 学習済みの #1 が無ければ、数詞複合語が anchor と同価格で index 0 を取る。どちらの段でも、段が書いた候補どうしの同価格は出した順）。採否は源との差で決める（源の近傍という契約。admission とは別の基準）
  - 履歴前に走るので、選んだ表記ゆれは他の経路と同じく学習で上がる。源は model 価格の経路だけ（提示からも、提示が価格を付け直した経路からも作らない）。記号の配置より前に走る（記号の経路は源にならない）
- **記号の配置**（`place_symbols`、提示の後・履歴前の #1 (anchor) を取る前。n・履歴の有無に依らず常に走る）: 記号エントリ（同梱 symbols 由来、lattice の外）を読み全体で `lookup` し、admission が価格で残す経路 (下の母集団) に同じ表記の経路が無いものを行順に足す（列が空か該当が無ければ何もしない）。位置は Mozc の `SymbolRewriter` の規則: 数える列（母集団）は admission が価格で残す経路（index 0、かな (identity)、履歴前の価格が anchor + `max(max_cost_gap, 4000)` 以内 — admission と同じ 1 関数 `admission_keeps`）で、既定位置 `p = min(3, 母集団の長さ)` から、表記が 1 文字の漢字・全部ひらがな (ー を含む)・全部カタカナの候補を飛ばした位置（`symbol_skip`）。記号は母集団の p − 1 番目の直後に入り、その価格を写す（`origin` / `priced_by` とも Symbol。写しなので列は価格順のまま、履歴の安定 sort でも位置を保つ）。index 0 は動かない（p ≥ 1）ので anchor・admission の幅・方針価格は記号に依らない。その読みに lattice の語が在るかで分けない。未学習の記号の価格は履歴で動かないので、後続の段は記号を下げる（学習で安くなった経路・Override 段の安い方針価格が前に入る、Viterbi #1 の引き戻し）か、学習済みの記号を #1 にするかしかしない
- **コスト差 admission**（`[candidates] max_cost_gap`、学習ブーストの後・n 本に絞る前）: 候補列に残るのは、履歴前の #1（rerank best）からのコスト差（履歴前の価格で測る）が `max(max_cost_gap, 4000)` 以内の経路と、#1 / この読みで（全体として、またはフレーズの分節として）確定したことのある表記（whole-path boost > 0）/ かな（identity、#263/#271）/ 記号（記号の配置が足した経路。価格は位置を保つための写しで判定の対象ではない）。かな救済（best + 4000）は差の床で常に残る。identity の免除と救済の床が #263/#271 の守り（rerank は経路を落とさないので、母集団に入った identity 経路は admission まで必ず届く）。提示は自分の価格で判定する（源より安くならないので、源が落ちれば提示も落ちる）。数字・カタカナはこの後に足す（admission の判定対象ではない。価格は下の Rewriters の方針価格で、価格・分節・学習ブーストとも母集団に依らない）。落ちた枠は候補列の後続（学習済み注入 / かな / 予測 / 辞書 lookup）が埋める。既定値の決め方と再評価の条件は `DEFAULT_CANDIDATE_MAX_COST_GAP` のコメント
- **n 本に絞る**: model 価格の経路を n 本数え、その間に並ぶ提示・かな救済・記号は枠を使わずに残る（提示が model 経路を押し出さない）。n 本目の model 経路より後ろの記号はここで落ち、候補列では辞書 lookup（5.）が足す（1-best（n = 1）では未学習の記号は常にこちら）。学習で履歴前の #1 が n 本から外れたら、n 本目の model 経路と入れ替えて 2 番目に戻す（n ≥ 2。間に並ぶ提示は残る。この後の Rewriters が #1 の前後に入ると 3 番目以降になる）
- **Rewriters**（`RewriteStage::Override`、n 本に絞った後）
  - `NumericRewriter` — 数詞の漢数字・半角・全角候補、助数詞つき複合語。漢数字の複合語（`二十三`）は履歴前の #1 の価格（anchor）、助数詞つき複合語は anchor − 500（助数詞の辞書コスト差を加算）で値付けし、index 0 も取れる（#239）。非複合語の漢数字（1 文字）・半角・全角は anchor + 13000（全角は +1、助数詞つきは助数詞の辞書コスト差を加算）
  - Latin 単位の助数詞（`ft` `ppm`。lattice のノードの `pure_latin` フラグと助数詞 role で判定、形成規則と同じ関数）は半角数字とだけ組む（`3ft`、半角の価格のまま）。漢数字の複合語・全角形（`三ft` `３ft`）は出さない。助数詞の辞書コスト差の基準（その末尾で最安の助数詞）は Latin 単位を除いて取る（同じ末尾に他の助数詞が無ければ Latin 単位の最安）ので、Latin 単位の有無で漢数字の複合語の価格は動かない。差は 0 で下を切る（半角形は anchor + 13000 を下回らない）。同じ価格になったときは日本語名の助数詞の形を Latin 単位の形より先に出す
  - `KatakanaRewriter` — カタカナ候補（anchor + 18000）
  - 18000 / 13000 は「既定の admission 上限（anchor + `DEFAULT_CANDIDATE_MAX_COST_GAP`）+ 10000 / + 5000」の固定値: 既定設定では admission が価格で残した全経路より後ろに並び、その位置が母集団（どの経路が n 本に入ったか）に依らない。実行時の `max_cost_gap` には追従しない（無効化しても価格は有限のまま飽和しない。数字は T > 13000、カタカナは T > 18000 のときだけ admission が価格で残す経路の間に入り得る）。既定 T を変えるとコンパイル時の等式検査が落ち、値を決め直させる。anchor は rerank best なので、1-best と候補列で rerank best が割れない読みでは方針価格も両幅で同じ
  - fallback（カタカナ・非複合語の漢数字・半角・全角）は同じ表記の経路が既に在れば何もしない（学習済み・identity の経路の価格と `priced_by` を書き換えない）。数詞複合語は既存経路以下の価格（履歴前）なら、その経路を複合語の経路（1 分節、`origin` / `priced_by` とも Numeric、自分の分節で学習ブースト）に置き換える（#239、#393。同価格は複合語 — 挿入で同価格の前に置くのと同じ）。既存経路の方が安ければ何もしない
  - どちらも生成した候補に学習ブーストを適用する（価格 = policy 価格 − ブースト）。学習済みの #1 との関係は §ブースト計算
- **文節グルーピング**: 接続行列 V3 に埋め込まれた POS ロール（`ContentWord` / `FunctionWord` / `Suffix` / `Prefix`）に基づき、形態素列を自立語 + 付属語のフレーズ単位にマージ

### CostFunction trait

```
CostFunction
├── word_cost(node) → i64
├── transition_cost(prev, next) → i64
├── bos_cost(node) → i64
├── eos_cost(node) → i64
└── conn() → Option<&ConnectionMatrix>（形成規則が POS role を引く接続行列。必須で、行列を持たない実装は None を返す = 規則なし）
```

| 実装 | 用途 |
|---|---|
| `DefaultCostFunction` | 辞書コスト + 接続行列コストをそのまま使用 |

学習ブーストは Viterbi のコスト関数ではなく、Reranker で適用する（コスト関数を汚染しない設計）。#1 の選び方は §ブースト計算

## 自動確定

Standard モードでのみ有効（`try_auto_commit` 内で `auto_commit_enabled` をガード）。長い入力を途中で区切って確定することで、composedKana の肥大化を防ぐ。

### 安定度トラッカー

`StabilityTracker` が候補列 #1 の経路（学習済みの #1 があればそれ、§ブースト計算）の先頭セグメントを監視し、同一リーディングが連続したカウントを記録する。

- **安定度閾値**: `count ≥ 3`（3 回連続で先頭セグメントが同じ）
- **セグメント閾値**: `segments ≥ 4`（パス全体のセグメント数が 4 以上）
- 両条件を満たすと、安定したセグメントを自動確定

### 連続 ASCII グルーピング

english サブモードで入力された連続 ASCII セグメントは、1 文字ずつではなく単語単位でまとめて自動確定する。

## 非同期候補生成

候補生成は Rust 側の `AsyncWorker` でバックグラウンド実行し、完了時に `LexSessionEvents` コールバックで Swift に結果を push する。

### アーキテクチャ

1. キー入力 → `LexSession::handle_key()` → セッションが `async_request` を返す
2. `handle_key` 内で自動的に `AsyncWorker` にサブミット
3. `AsyncWorker` のワーカースレッドが候補を生成
4. 完了時に `LexSessionEvents::on_async_response` を呼び、セッションを更新した上で `LexKeyResponse` を Swift に渡す
5. Swift 側は main thread に dispatch して IMKit / 候補パネルに反映
6. 結果が stale（generation counter 不一致）なら破棄

### AsyncWorker

| スレッド | 優先度 | 内容 |
|---|---|---|
| Candidate | `.userInitiated` | 候補生成（Standard / Predictive） |

- `AtomicU64` generation counter で staleness を管理
- mpsc チャネルの drain-to-latest で最新リクエストのみ処理
- ワーカースレッドは `LexSession` Drop または `shutdown()` で join される
- foreign callback 呼び出しは `catch_unwind` で保護

## 学習機能

### データ構造

- **ユニグラム**: `reading → surface → HistoryEntry`（最大 10,000 件）
- **バイグラム**: `prev_surface → next_reading → next_surface → HistoryEntry`（最大 10,000 件）
- **HistoryEntry**: `frequency: u32`, `last_used: u64`（Unix epoch）

### ブースト計算

```
boost = min(frequency × 3000, 15000) × decay(last_used)
decay = 1.0 / (1.0 + hours_elapsed / 168.0)
```

- 半減期: 1 週間（168 時間）
- `now`（`hours_elapsed` の基準）は読み経路が呼び手から受け取る。壁時計を読むのは入口だけ（1-best と候補列で別々に 1 回ずつ、lextool / dictool は起動時に 1 回）
- 書き込み経路も呼び手の `now` を使う: `record` は壁時計を 1 回読んで `record_at` に渡し、`record_at` はその `now` で容量 evict する。WAL replay・`apply_batch`・open（`open_recovering` / `open_with_wal`）の evict も呼び手の `now` で採点する（engine の open は起動時に 1 回、ライブの確定は確定時に 1 回読み、frame の日付と evict で共有する）。壁時計のままなのは隔離ファイル名、チェックポイントのヘッダ時刻、v1 backup の期限判定
- 最大ブースト: 15,000（frequency ≥ 5 で到達）
- Reranker が Viterbi 後のパスに対してブーストを適用し、学習した変換を優先する
- **学習済みの #1**: 学習済み = この読みで（全体として、またはフレーズの分節として）確定したことのある表記（whole-path boost > 0。候補選択・そのまま確定・自動確定のどれで記録されたかは区別しない）。学習ブースト段の経路（N-best の母集団に在るもの）と Rewriters の生成物（数字・カタカナ、同じブーストを受ける）に学習済みがあれば、その中で最安（価格 = model または policy 価格 − ブースト）を #1 に置き、残りは価格順のまま。ブーストが価格差に届かなくても学習済みが #1 になる。この段より後の Rewriters は、未学習の候補で学習済みの #1 を動かさない
  - 母集団の外（oversample の外）の学習済みは、注入（候補列の 2.）で列には入るが #1 にはならない。母集団に在る学習済みは #1 の候補になる（#1 になるのは学習済みのうち価格 − ブーストが最安の 1 本）。1-best（打鍵ごとの同期表示）は母集団が候補列より小さいので、候補列だけが学習済みを #1 にする読みがある（候補到着時に表示が変わる、#361。差の源は 1-best（10 / 30）と候補列（`population(n, h)`: n ≥ 2 は `max(3n, 床)`、既定の n = 20 で 60）の母集団の大きさ。`lextool widths` が両幅の母集団・先頭経路・候補列 #1 の出どころを並べて出す）。数字・カタカナの方針価格は anchor 基準の定数で、方針価格の経路は分節・学習ブーストとも母集団に依らないので（#393）、anchor が両幅で同じ読みでは割れの源にならない。ただし表記の価格の持ち主が幅で入れ替わる場合（fallback が同じ表記の経路を見つけて何もしない幅と新規に足す幅、数詞複合語より lattice の同表記の経路が厳密に安い幅）は残る
  - 記号は記号の配置が足す候補列の経路（履歴前）なので、他の経路と同じく学習ブーストを受け、確定したことのある記号は #1 になる（1-best でも）。未学習の記号は #1 にならない（p ≥ 1）
  - ユーザ辞書の登録語は学習済み扱いではない（学習済みがあればその下に並ぶ。登録語を 1 回確定すれば学習済み同士として価格で争う）
  - かなは救済価格（best + 4000）− ブーストで学習済みの漢字と争う（同じくらい古い 1 回ずつの学習なら漢字が #1）。候補列では、学習済みのかなは #1 が学習済みならその直下（2 番目）に移る（価格によらない、候補列の 3.）
  - 自動確定は候補列 #1 の先頭フレーズを確定し、それも学習として記録する: 学習済みの #1 を自動確定すると、その学習は新しくなる
- #1 の選定では、decay は学習済み同士の比較にだけ効き、学習済みと未学習の比較には効かない（#2 以降は decay 込みの価格順）。既定値（半減期 168h / 最大 15,000）では 1 回の確定のブーストが 0 になるまで数十年かかるので、学習済みは容量 evict か削除まで #1 の資格を持ち続ける。別の表記に変えるには、候補列にあるその表記を確定して学習済み同士の価格で上回らせる（何度も使った表記は 1 回では抜けないことがある）か、Fn+Delete で学習を削除する（次に安い学習済み、無ければ model の順に戻る）
- 学習済みサーフェスを候補上位に注入（N-best 直後、boost 降順。同点は最終利用の新しい順、次に表記順）

### バイグラム後続探索

`bigram_successors(prev_surface, now)` は、指定サーフェスに続くバイグラムエントリを検索し、`(reading, surface, boost)` のリストをブースト降順（同点は最終利用の新しい順、次に `(reading, surface)` 順）で返す。Predictive モードの bigram chaining で使用される。

### LearningRecord

| バリアント | 説明 |
|---|---|
| `Committed { reading, surface, segments }` | 確定時に生成。FFI 層が `UserHistory::record_at()` で whole-reading + sub-segments の 2 段階記録 |
| `Deletion { segments }` | ForwardDelete 時に生成。FFI 層が WAL に `Tombstone` frame を append（毎回 `F_FULLFSYNC`）し、`UserHistory::remove_entries()` でメモリから削除、非同期スクラブ compaction で checkpoint から物理消去。no-op 判定の条件は §個別削除 |

### 個別削除

候補選択中に Fn+Delete を押すと、選択中の候補に対応する学習エントリ（ユニグラム + バイグラム）を削除する。削除は WAL に `Tombstone` frame を書き込んで（書き込み時に `F_FULLFSYNC`）耐久化し、replay 時に削除が再適用されるため WAL リプレイで復活しない。物理スクラブ（旧 checkpoint と過去 Committed frame に残る文字列の消去）は直後に非同期 compaction をスケジュールして行い、`scrub_pending` + `compact_gate`（Mutex）で直列化する。

学習されていない候補の削除（no-op）には Tombstone を書かず `F_FULLFSYNC` を払わない。**ただし「メモリに無い」は「ディスクに無い」を意味しない** — 退避（§退避）で落ちたエントリや、耐久化が確立しなかった削除の対象は、メモリから消えていても直近の checkpoint には残っている。これらのキーは `DurableResidue` として記録され、no-op 判定から除外して必ず Tombstone を書く（そうしないと削除が黙って無効になり、次回起動で復活する）。キー単位で追跡するため、退避が起きても**それ以外の未学習候補の削除は fast path のまま**。この状態は次の compaction 成功で解ける（追跡キーが上限に達した場合のみ、キー単位の追跡を諦めて「常に Tombstone を書く」保守動作に退避する。上限は 1 compaction 区間では到達しないよう設定してあるので、これは checkpoint が失敗し続けている状態の症状）。

Tombstone の WAL 耐久化が失敗した場合（`Io` / `SyncFailed`）は、フォールバックとして checkpoint を**同期的に**書き出して削除を永続化する（`durability_failed` → `run_gated_compact`、design §5.4）。**その checkpoint も失敗した場合**（削除が WAL にも checkpoint にも届かない二重障害）は握り潰さず、`durability_issues()` の `DeletionNotPersisted` として報告する（§保存の「実行中の耐久性報告」）。この報告はプロセスローカルなので、同じ二重障害を sidecar marker にも記録して次回起動に引き継ぐ（§保存の「未永続の削除の引き継ぎ」）。

### 保存（WAL + Checkpoint、LXUD v2）

- **Checkpoint**: LXUD v2（32 バイト固定ヘッダ: マジック `LXUD` + version 2 + flags（bit 0 = `wipe_pending`、全消去が途中。下記）+ `applied_seq` + created_at + body_len + CRC32、body は bincode。CRC はヘッダ先頭 28 バイト + body を保護 — `applied_seq` は replay filter を駆動するため無防備な bit flip を許さない）。v1（マジック + version 1 + bincode）の reader を保持し、起動時に一回で v2 へ migration（元 v1 は `.v1.bak` へ best-effort 退避）
- **WAL**: `user_history.lxud.wal`（8 バイトファイルヘッダ `LXWL` + version 2。フレーム形式: payload_len + CRC32(seq+payload) + seq + bincode(`WalRecord::Committed|Tombstone`)）
- **seq**: WAL フレームは単調増加の連番を持ち、checkpoint ヘッダの `applied_seq` が「効果を含む最後の seq」を記録。replay は `seq > applied_seq` のフレームのみ適用するため、checkpoint 書き込みと WAL truncate の間でクラッシュしても二重適用が構造的に起きない
- **書き込み**: 確定時に WAL append（Committed は 50 frame ごとに write barrier = `fcntl(F_BARRIERFSYNC)`）、閾値到達で background compaction（checkpoint を tmp + `sync_all` + rename + 親 dir fsync（best-effort・log-only）で書き出し + 条件付き WAL truncate）。compaction の排他は `compact_gate` (Mutex)、削除・障害後の即時要求は `scrub_pending` で直列化。削除は `Tombstone` frame（削除の WAL 表現、書き込み時に毎回 `F_FULLFSYNC`）を append し、直後に非同期スクラブ compaction をスケジュールして物理消去する。全消去（`clear`）は**消去中の印 `wipe_pending` を付けた**空 checkpoint（`applied_seq` = WAL の最大 seq とメモリの値の大きい方）を先行書き込みしてコミットポイントとし、以後どのクラッシュ点でも空履歴に収束する（次の起動は下記のとおり続きをし、履歴を開けている `clear` なら、印を知らない旧版でも旧 WAL frame は全て skip される）。コミットポイントの後の物理段は、claims / 台帳の整理 → メモリの空化 → 追記の停止 → commit-log の wipe（世代の加算 + unlink、§コミットログ）→ 回復 artifact の掃除（lexime が作る非 live な家族メンバー — `<cp>.*` のうち `.corrupt-` を含むもの・`.tmp` で終わるもの、v1 の `<stem>.tmp`、`.v1.bak` — を固定名 → 1 回の列挙の順に全部試し、marker と marker の tmp は射影が扱うので除く。手動コピー `*.bak` は対象外。リンクはリンクだけを消してリンク先は追わず、「リンク先未消去」として残存に数える。空の directory は消し、中身のあるものは触らず残存に数える）→ WAL を空にする（truncate。失敗するか、空にしても読めない（次の起動が履歴を開けない）なら名前を消す。名前を消すのは全消去だけで、compaction はしない）→ 親 dir の fsync（失敗は log-only。ただし unlink の巻き戻りは消した入力の復活なので、checkpoint の rename の巻き戻りと違い無害ではない）→ **今の状態を印なしで保存**し、成功したらメモリの印も外して追記を再開、の順に走る。どの段が失敗しても後続の消去は走り、残ったものがあれば `Err`（名前と件数。名前は固定パターンで入力文字列を含まない。例外は台帳の整理に含まれる marker の unlink 失敗で、入力文字列を持たないため `Err` にせず compaction に再試行させる）。WAL を最後にするのは、印を知らない旧版に戻した時にも起動時の backstop（空 checkpoint が全 frame を skip させ、`frames_skipped > 0` が compaction を推奨して WAL を物理的に書き換える）があるのが WAL だけだから。
  - **印の不変条件**: ディスクの checkpoint に印がある間、WAL・commit-log・回復 artifact に入っているのは**消去前の内容だけ**。だから印を見た起動は中身を調べずに消してよく、印が無ければ何も消さない。これを守るために、印がある間は WAL と commit-log への追記を止める（`HistoryWal` / `CommitLog` の `suspended`。WAL の `frozen` はファイルの形の性質で truncate が成功すると解けるので、兼用しない）。停止中の学習はメモリと、確定ごとの compaction が書く（印つきの）checkpoint に残る
  - **再試行しても消せるようにならないもの**（リンク先・中身のある directory）だけが残った時は、`Err` で知らせるが印は外し追記も再開する。消せなかったファイル・列挙の失敗・最後の保存の失敗では、印も停止も残す。最後の保存の rename は成功し親 dir の fsync だけ失敗した時は、全消去としては成功（`Ok`）だが、この起動の間は追記を止めたままにする（電源断で印つきの名前に戻ると、次の起動が追記した分を消すため）
  - **続きをするのは次の起動か、もう一度の `clear` だけ**。起動時は WAL を読まず（隔離もしない）、同じ消去を走らせ、読み込んだ checkpoint の内容を印なしで保存する。結果は `OpenReport.wipe` に載り、残っていれば Swift が `EngineInitFailure.historyWipeIncomplete` の行を出す（`clear` 直後の失敗は設定画面のダイアログで知らせ、再起動のボタンを出す）。`Unflushed` の削除マーカーは消去前のものなので撤回し、`Lost` は通常の規則に従う
  - **限界**: 印つきの保存の後に電源断で checkpoint の名前が巻き戻ると、旧履歴が戻り何も消えない。印のある checkpoint が、CRC 不一致や通常ファイルでないこと（外部が symlink に置き換えた等）で隔離されると、印は無いものとして扱う（WAL に消去前の frame が残っていれば再生され、消した入力が戻る）。「消去が途中」と次のどれかが重なった時だけ、消去後の学習を消しうる: 親 dir の fsync の失敗に続く再起動と電源断、印を無視する旧版で使ってから新版に戻す、別プロセスとの同時実行。起動時の続きで、消せない物（リンク先・中身のある directory）だけが残った時は、印を外すので行はその起動にしか出ない。それがメニューを出さない IMKit の probe 起動だと、知らせは NSLog にしか残らない（隔離の行 `historyDataLoss` と同じ寿命）
  - commit-log・WAL が symlink の時はリンクだけを消し、リンク先は残るので `Err`（次の clear は成功）。checkpoint が起動後に symlink に変わっていた時も同じ（`rename` がリンクを置き換え、リンク先は残るので `Err`）。その前に compaction がリンクを置き換えていれば報告できない（既知の限界）。履歴を開けなかったプロセスの `clear`（checkpoint や WAL を読めない時。#433）は、中身を読まずにパスだけから同じ手順で消す（`wipe::erase_unopened`: 印つきの空 checkpoint を保存 → 削除マーカーと対象を消す → 印なしで保存）。WAL の最大 seq は分からないが、印がある間は WAL を読まないので要らない（**限界**: この消去が途中で止まり、次の起動が続きをする前に印を知らない旧版へ戻すと、残った WAL が再生され、消した入力が戻りうる。親 dir の fsync が失敗し、電源断で WAL の unlink だけが巻き戻った時も同じ）。checkpoint を保存できなければ何も変えずに `Err`。同じ履歴を別プロセスが開いていないことは確かめない（1 つのパスに書き手は 1 つ、の前提）
- **場所**: `~/Library/Application Support/Lexime/user_history.lxud`（family: `.wal` / `.tmp` / `.v1.bak` / `.corrupt-<epoch>` / `.deletion-pending`）
- **起動時（エンジン経路）**: `recovery::open_recovering` — checkpoint ロード → WAL replay（evict なし + 事後 1 回）→ in-memory 復元。破損と、通常ファイルでない物（symlink・FIFO・directory）は `.corrupt-<epoch>` へ隔離（直近 3 個保持。中身のある directory は消さずに残る）して空で継続、WAL 末尾破損は last-good オフセットで物理修復。checkpoint に `wipe_pending` があれば WAL は読まず、全消去の続きをする（上記）。どのファイル状態でも起動は成功し学習は継続する（`OpenReport` に結果を記録。Err は EACCES 等の環境障害のみ）。`OpenReport` は v1→v2 migration の commit 失敗（`migration_failed`。v1 ファイルは温存する。再試行のタイミングは経路による — legacy WAL を消費していた場合は WAL が frozen になるため `appends_frozen` 由来の起動時 compaction が副作用として v2 checkpoint を書き変換を完了させ、そうでなければ次回起動が再試行する。**compaction は migration ではない**（`.v1.bak` 退避も `Migrated` 状態設定も行わない）ため、失敗した migration の再試行に compaction を使うことはしない — commit が失敗している経路でそれを走らせると v1 ファイルを潰す。`.v1.bak` は design 決定 #13 どおり best-effort のままで、正しさの前提条件ではない）と append 凍結（`appends_frozen`。このセッションの学習は compaction が heal するまでメモリのみ）も持つ。`migration_failed` は `checkpoint_state` / `wal_state` が健全値のまま真になりうるので独立フィールドが要る。`appends_frozen` は逆に `RepairFailed` / `Quarantined` と同時に立つ場合もあり（凍結の経路のうち健全値のままなのは legacy WAL つき migration 失敗のみ）、どちらの向きにも畳めない — どちらも `checkpoint_state` / `wal_state` は健全な値のままなので、それらだけでは正常起動と区別できない
- **実行中の耐久性報告**: `durability_issues()` が「いま成立している」耐久性の問題を severity 順のリストで返す（`OpenReport` の実行中版）。①`DeletionNotPersisted` — 削除の WAL 耐久化（append の `Io` / `SyncFailed`）と §5.4 の同期 checkpoint fallback が両方失敗した状態。**半分ずつ意味が違う**: frame が WAL に届かなかった (`Io`) 側は削除がメモリのみで起動時 heal が無い（旧 checkpoint が勝つ）が、frame は届いて flush だけ失敗した (`SyncFailed`) 側は replay が削除を再適用するので、失うのは電源断のみ。ユーザー向け文言が再起動に言及しないのはこのため（後者では再起動が救済側）。世代カウンタを 1 つの atomic に 3 本（`raised_memory_only` / `raised_deletion` / `covered`、各 21bit）詰めて管理し（1 load で両方の事実が同時点の値になる — 2 つの atomic に分けると間に raise が入ったとき同時には成立していないペアを返し、重い方の行を落とす）、raise は wal ロック下・メモリ適用の後、被覆は「durable set がその削除を含まなくなる」2 点＝ compaction の `save` 成功と `clear` の空 checkpoint 成功。compaction は snapshot **前**に世代を読むため、snapshot 後に立った raise を誤って被覆しない。②`LearningMemoryOnly` — WAL frame が付かないまま適用された確定があり、それをどの durable checkpoint も含んでいない状態。**当初は `is_frozen()` から導出していたが、根拠だった「確定が memory-only」⟺「WAL frozen」は偽**: frozen guard で弾かれた確定は seq 採番に到達せず `last_appended_seq` が動かないため、その確定より前の snapshot を持つ進行中 compaction が `truncate_covered` を通って freeze を解除しうる — 確定は checkpoint にも WAL にも無いまま報告は clean になる。よって導出をやめ、①と同じ台帳に `raised_memory_only` として載せた（freeze は「ファイルが追記可能か」という本来の意味に戻り、`OpenReport` だけが読む）。壊れたディスクでは両方立つのが定常なので単一 enum には畳まない。読み取りは atomics のみで wal ロックを取らない（キー処理スレッドが append 中ずっと保持しているため）。Swift は `EngineControlService` 経由でポールし、`DegradedStatus` がステータスメニューの行に落とす（`menu()` は開くたびに再導出するので latch しない。ただし**回復の検知は受動的**で、行が消えるのはディスク回復後の次の確定操作が compaction を走らせた時点。`Io` 側は frozen が全 append を失敗させるので次の確定で再試行されるが、`SyncFailed` 側は frozen にならないため閾値 (1000 frame / 1 MiB) まで待つ。定期 compaction も終了時 flush も無いので、入力を止めたユーザーには行が残り続ける。逆に、append は失敗するが checkpoint は書ける状態（WAL だけが書けない、全消去が未完で追記を止めている、など）では、確定ごとに raise → その heal compaction が被覆、となるため行は確定の合間に消える — その瞬間は実際に durable checkpoint がメモリを覆っているので正しい。latch する `EngineInitFailure` とは寿命が違うため統合しない。runtime 行は init failure の有無に関わらず出す（`menu()` は「行があるか」で判定し、エンジンが degraded かでは判定しない）— 起動 clean・実行中に故障が主シナリオだから）。**このリストは意図的に 2 項目で、耐久性の問題を網羅しない**: 削除自体は durable だが物理スクラブが遅延しているだけの状態（scrub compaction の `save` 失敗 #311、`spawn_compact` の恒久失敗）は報告しない。また**このリストはプロセスローカル**で、`Io` 側の削除が実際に復活する再起動時には残らない — その一線だけは sidecar marker が引き継ぐ（下記「未永続の削除の引き継ぎ」）。**①には第 3 の発生源がある**: 前セッションの `Unflushed` marker を replay が適用し、かつ durable checkpoint がまだ覆っていない起動では、起動時に台帳へ直接 seed される（wal ロック外・起動時 1 回）。replay は page cache から読めたことしか証明しないので、durable checkpoint が覆うまでは実際に「いま成立している」耐久性の問題であり、`replayed_deletion` 由来の起動時 compaction が撤回する
- **未永続の削除の引き継ぎ**（#312）: 二重障害で失われた削除を sidecar `user_history.lxud.deletion-pending`（16 バイト固定: magic `LXDM` + version + flags + witness_seq）に記録し、次回起動の `OpenReport.deletion_lost` として報告する。checkpoint ヘッダの reserved バイトは使わない — raise 条件そのものが「checkpoint 書き込みの失敗」なので必要な瞬間に書けないチャネルに乗ることになり、in-place のヘッダ書き換えは CRC（先頭 28 バイトを保護）の再計算を tmp+rename の外で行うことになる。
  - **記録内容は 2 種**: frame が WAL に届かなかった `Io` 側は `Lost`（無条件に報告）、frame は届いた `SyncFailed` 側は tombstone の seq を witness に持つ。
  - **書き込みは read-modify-write で merge**（`Io` が吸収、witness は max）。`SyncFailed` は WAL を凍結しないので、凍結を解いた compaction のあとに `Lost` の上へ `Unflushed` が来る経路が実在し、全置換だと抑止可能な witness に格下げされる。書き込みに失敗した主張はセッション内にも保持し、次の raise が再表明する（memory-only な raise でも — 射影されるのは claim であって、その raise が持ってきた breach ではない）。
  - **`NotFound` だけが clean**。デコードは**フィールド検査ではなく writer との往復**で行い、`encode` が生成しうるバイト列だけを受理する（長さ・magic・version・flags・reserved・witness の 0/非 0 整合がすべて一度に閉じる — フィールド検査は 4 回続けて取りこぼした）。読み取り失敗も同様に報告側。**regular file 以外は開かない**（履歴の家族への**書き込み**にも同じ規則を適用する — WAL の追記 / truncate、末尾修復、commit-log。リンク先は触らず `Err`。`.v1.bak` は tmp + rename で書くので、リンクは置き換わりリンク先は変わらない。checkpoint / WAL の**起動時の読み取り**も同じ規則で、拒否した物（symlink・FIFO・directory）は破損と同じく隔離して空で続ける (#441)。リンク先は読まない。ユーザ辞書だけはリンクを追って読み、行き着いた先が通常ファイルでなければ `Err` にする） — marker の位置に FIFO があると read-only の `open` が writer を待って無限ブロックし、起動時同期経路なので IME が起動不能になる (検査の仕方は下記の書き込み側と同一)（破損は報告方向にしか倒れないので CRC 不要。読み取り失敗を `Err` にすると sidecar 1 個で履歴 open 全体が落ち学習が止まる）。**書き込みは共有の `write_atomic`（tmp → fsync → rename → 親 dir fsync）**。`rename` は宛先の symlink / FIFO を**追従せず置換**するので、「リンク先を上書きする」「unlink 失敗を見ずに create する」が構造的に消える。親 dir fsync は checkpoint / user dict では **best-effort・log-only** (§6) だが、**marker ではそうしない** — その根拠 (「最悪でも 1 つ前のファイルに巻き戻るだけ」) が marker にだけ成立しないため。巻き戻り先が「1 つ前の完全な状態」である store では recency を失うだけで次の書き込みが取り戻すが、marker の 1 つ前は**より弱い claim** (`Lost` に昇格した直後なら抑制可能な `Unflushed{seq}`、初回書き込みならファイル自体が無い) であり、これは形式が唯一倒れてはいけない向きである。よって `write_atomic_staged` は成功側も **`Durable` / `NameUnconfirmed` の 2 値で返し**、marker は後者を `MarkerState::Unknown` として記録する — どの desired state も満たさないので毎コミットの照合が再アサートし続け、`flushed != Holds(Lost)` の freeze 述語により **`Lost` が durable に名付けられるまで append は凍結されたまま**になる。`AtomicWriteFailure` の doc が既に述べていた「どの段階まで行ったかは caller には推測できないので writer が言う」という原則を、成功パスにも適用しただけで新しい機構ではない。なお**除去**側は best-effort のままでよい: unlink の巻き戻りは古い marker を復活させる = 過剰報告であり、報告方向にしか倒れない (空の履歴に対する `Lost` は「両方空」規則が反証する)。**tmp 側も同じ保護が要る**: rename が守るのは宛先だけで、tmp は名前で open されるため素の `File::create` は symlink を追ってリンク先を truncate し、reader のいない FIFO では無限に待つ（marker の writer はキー処理スレッド上）。`O_NOFOLLOW | O_NONBLOCK` で open し、得た fd に対して `fstat` で regular file を確認する — 事前の `symlink_metadata` 検査では検査と open が同じ名前を 2 回引くので、その間に差し替えられると元の罠がそのまま残る。**読み取り側も同じ 1 回解決**にする (marker の位置に FIFO を置かれる経路は起動時同期)。なお `rename` が昇格させるのは fd ではなく**名前**なので、open と rename の間に tmp を差し替えられる窓は閉じない — POSIX に fd ベースの rename が無く、tmp を一意名にすると「論理的な marker は canonical + orphan tmp の対」が壊れ、rename 直前の stat は窓を狭めるだけで閉じたように読める。そもそもこのディレクトリに書ける主体は宛先を直接上書きできるので、窓を突く必要が無い。塞がずに明記する。一時期これを手書きの in-place 書き込みに置き換えたが、その唯一の理由（tmp+rename のクラッシュ窓が、より強い claim を読まれない sibling に残す）は **`read` が marker と orphan tmp を merge する**ことで根から閉じた — orphan は claim を強めることしかできない。**論理的な marker は `.deletion-pending` と `.deletion-pending.tmp` の対**である: `read` が orphan を merge する以上、除去も両方を対象にしなければ claim が生き残る（`Lost` の orphan が毎起動で報告を復活させ、ack でも消せない — 隠蔽を直した結果として latch を作り直すことになる）。どちらのパスも、**空の**ディレクトリなら placeholder として除去するが、**中身があるものは消さない**（外部の restore が置いたものであり、main thread で無制限のツリーを歩くことにもなる）。除去は成否を返し、消せなかった場合はレポートを負ったままにする — 「消せない行が残り続ける」問題は、黙って消したことにするのではなく**消せなかったと言う**ことで解く。
  - **`Lost` の主張は、durable set と読み込んだ状態の両方が空なら空虚**として撤回する（`clear` が空 checkpoint から台帳を被覆するのと同じ根拠 — 生き残ったと言っているエントリが 1 つも存在しない）。これが無いと、marker を unlink できなかった全消去が、次回起動で空の履歴に対して警告を出す。**両方を要求する**のは、片方だけの規則がそれぞれ一度ずつ誤ったから: durable set だけだと、隔離された空の checkpoint に WAL replay がエントリを戻す経路で黙る。読み込んだ状態だけだと、replay された tombstone がメモリを空にする一方で checkpoint にはエントリが残り、電源断でそれが戻る — しかも**デコードは malformed も `Lost` に倒す**ので、その主張が本当は耐久性についての witness だった可能性を排除できない。両方を要求すると「ディスクにも無く replay でも戻らない」という主張が実際に必要とする条件そのものになり、**明示的に書かれた `Lost` と malformed からのフォールバックを区別する必要も消える**（checkpoint が何かを保持している限りどちらも反証不能）。`Lost` に限る点は変わらない: `Unflushed` は存在ではなく耐久性の主張なので、空であることは何も settle しない。
  - **それ以外の起動時撤回は durable checkpoint に対してのみ**。判定は「`open_recovering` が返る時点でディスク上にある checkpoint」= migration 経路ではこの関数自身が書いたもの、に対して 1 回だけ行う。witness が *replay* で満たされた場合はこれに当たらない — page cache から読めたことしか証明していない（失敗したのは flush）ので、実行中の台帳に「未被覆の削除」として引き継ぐ（したがって migration が削除を含む checkpoint を書いた起動では、この引き継ぎ経路には落ちず撤回される）。どちらでも満たされなければ報告し、**その場で `Lost` に昇格**させる。**これは最適化ではなく必須**である: seq は 1 つの WAL ファイル内の*位置*であって epoch ではなく、witness の判定 `seq > applied_seq` は**高水位標に対する不等式**なので、ファイルが差し替わったあとは witness より上の任意の frame がそれを「適用済み」と答えてしまう — その tombstone が新しい系統に存在したかどうかと無関係に。一時期ここに**採番の下限** (`set_seq_floor`) を入れたが撤去した: 不等式に対して「クレームが名指す 1 つの番号を飛ばす」ことは何も変えない (gap は合法)。「これで世代整合を epoch で守る規律になる」と書いたのは誤りで、*位置*に下限を置いても同一性は生まれない。**報告が負われている間、ディスクがまだ `Lost` を言っていなければ append を凍結する** — witness に答えてしまう状態を、系統非依存の形が着地するまで進めない。
  - **撤回は 5 経路で、それぞれ根拠が違う**: ①起動時、witness が**その時点で durable な checkpoint**（`durable_applied_seq`）に覆われていた場合 — save 成功と unlink の間のクラッシュの残骸か、migration commit 自身が覆う checkpoint を書いた場合。checkpoint に `wipe_pending` があれば `Unflushed` は seq によらずここで撤回する（消去前の主張）。①' 起動時、上記の「両方空」で `Lost` が空虚と判定された場合（根拠が最も違うのはこれ — 覆っている checkpoint は無く、*主張の対象が存在しない*）②compaction の `save` 成功（ledger の被覆と同一の wal guard 下 — CAS 成功と unlink の間に新しい raise が入る窓は決定的テストで守れないため、guard witness を型で要求して表現不能にした）③`clear` の無条件削除（前セッション由来の marker は当セッションの台帳を動かさない）④`ack_open_report()`。**②は継承クレームには効かない** — 当セッションが書く checkpoint は*復活したエントリ*を永続化するので、前セッションの未配信レポートについては何も settle しない。よって未 ack の継承レポートがある間、②は unlink しない。
  - **起動時の撤回が unlink に失敗したら `compaction_recommended` に載せる**。判定自体は恒久的（主張の対象は消えており、以後の学習はそれではない）だが、記録できる場所が今まさに消せなかったそのファイルしかないので、負債を runtime に渡す。runtime 側の射影は stale な marker を retry するが、それが走るのは compaction のときだけで既定では 1000 frame 先 — その前に再起動すると、replay で非空になった履歴に対して marker を読み直し、この起動が撤回済みと判定した損失を報告してしまう。**`deletion_lost` も同じ経路に載せる**（ディスクがまだ `Lost` を言っていない場合に限る）— 「compaction が復活したエントリを祝福してしまうから載せない」という旧規則は誤りだった: `inherited_owed` はセッション台帳の外にあるので cover は報告を settle できず、compaction がするのは無条件 marker の再射影だけである。昇格が失敗したときそれを促すものが他に無いため、これは必須。

    ただし **marker 由来かどうかに関わらず、v1 checkpoint が commit の再試行を待って残っている間は `compaction_recommended` 自体を veto する**。compaction は migration ではない（`.v1.bak` も `Migrated` も踏まずに v1 の上へ v2 を書く）ので、v1 のバイトが唯一の複製である経路でそれを走らせると破壊する。これは *compaction を走らせること自体*の性質なので、**拒否は `run_compact_impl`（書き込みを行う唯一の場所）に置く**。スケジューラ側で gate するのは原理的に取りこぼす: 現状 5 つ（起動時ヒント / scrub 分岐 / 閾値 / `clear` の heal / `FollowUp`）あり 6 つ目を止めるものが無く、実際 1 つずつ塞いで 3 ラウンド費やしたうえ scrub 分岐が残っていた。起動時ヒントとスケジューラ 2 箇所（`spawn_compact` / `spawn_threshold_compact`）も落とすが、それは拒否する worker を spawn しないための最適化にすぎない（veto 中は閾値が永久に解消しないので、放置すると劣化セッションが確定ごとにキー処理スレッドから OS スレッドを作り続ける）。**veto は起動時の観測ではなく「いまそのパスに v1 のバイトがあるか」なので、`clear` の空 checkpoint 書き込み成功（コミットポイント）で解除する** — 全消去は未 migration の複製ごと履歴を supersede するのが意図であり、起動時 report のまま握り続けると `clear` 自身が投げる heal（WAL を空にできなかった時）まで拒否して、消去前の入力が凍結した WAL に再起動まで残る（設定画面からの全消去は再起動しない）。legacy WAL を消費した場合だけは例外で、そこでは compaction こそが意図された heal（WAL が凍結され、それを解除する compaction が副作用で v2 checkpoint を書いて変換を完了させる）。
  - **射影の照合は「コミットごと」が正準で、それ以外はすべて順序か promptness**。ディスクが射影と一致することを保証するのは `apply_records` が wal ロック下・append の**前**に行う照合であって、個別のイベントに足した retry ではない。*一部のイベントでしか照合しない記録は射影ではなく無効化つきキャッシュ*であり、実際レビューは 6 ラウンドかけて「そのイベントでは retry されない」を 1 つずつ (ack / 全消去 / compaction の cover / 起動時の削除 / 起動時の promotion / その compaction 自身) 出し続けた。append の**前**なのは、閉じたい害が「未昇格の witness を追い越して WAL が進む」ことだから。健全時は `flushed` との比較 1 回で syscall ゼロなので、キー処理経路に置ける — これが成立するのは次項で `flushed` を観測から始めているため。起動時 compaction のスケジュールと全消去の heal は promptness であって正しさの担い手ではない。
  - **ディスク上のより強い記録は、より弱い desired を満たす**(等値ではなく merge 束で判定)。`merge_write` は要求された `Unflushed` を生き残った `Lost` に吸収するので、等値判定だと desired に到達できず、毎コミットがキー処理スレッドで full sync を払い続ける livelock になっていた。逆向き — witness が無条件クレームを覆う — は成立しない。
  - **書き込みが「実際に何を残したか」を返し、信念にはそれを記録する**。`merge_write` は merge するので、生き残った `Lost` の上に `Unflushed` を要求しても残るのは `Lost` — 要求の方を記録すると、ディスクが一度も持たなかった信念を抱え、次の照合が「既に一致」と見て skip する。何が landed したかを知っているのは writer だけなので、writer が返す。
  - **「ディスクに何があるか」は 3 値**（`MarkerState`: 不在 / このバイト列 / **不明**）。ファイルはあるが誰も読めていない状態は前 2 者のどちらでもなく、これを「不在」に潰すと、読めない marker の unlink 失敗が「解決済み」に見えてしまう（射影が一致と判断して skip し、生き残ったファイルが次回起動で誤報を出す）。`Unknown` はどの desired とも一致しないので retry を skip できない。
  - **報告が負われていて、ディスクがまだ `Lost` を言っていない間、append を凍結する** — sidecar が学習を止めてよい唯一のケース。読めない marker であれ、昇格に失敗して残ったデコード済み `Unflushed{seq}` であれ、いずれも witness に答えてしまう状態を進めてはならない (上記のとおり floor では守れない — 撤去済み)。凍結が解けるのは昇格が着地したときだけで、`frozen` は元々「このファイルに追記するのは安全でない」という意味なので新機構ではない。**ただし「着地」は canonical file だけを見て判定しない**: `write_atomic` は rename の前に tmp を flush するので、rename だけが失敗したケースでは orphan tmp が正確なバイト列を耐久化しており、論理的な marker (canonical + orphan の対) は既に主張を持っている。ここを失敗扱いにすると、毎コミット凍結 → compaction が解除 → 次のキー入力でまた凍結、が永久に続く。どの段で失敗したかは **writer が返す** (`write_atomic_staged` の `NotDurable` / `FlushedNotRenamed`) のであって、バイト列を読み戻して比較するのではない — `write_all` が完了したあとに `sync_all` が失敗した場合、page cache 上のイメージは一致するのに耐久化されておらず、それを「着地した」と扱うのがまさにこの sidecar が塞ぐべき電源断の穴になる。表現可能な上限の witness については、`+1` が debug で UniFFI コンストラクタ越しに panic し release で seq 0 を配るので、**採番する場所で拒否する** — 凍結では*種類が違う*。`frozen` は「このファイルは追記可能な v2 形ではない」であって compaction がファイルを書き直せば正当に解除されるが、ファイルを書き直しても番号は増えないので、heal が wrap をそのまま戻してしまう。採用時は saturating にし、`u64::MAX` は「使う」のではなく「拒否する」(それを割り当てると後continuation が表現できないため。2^64 のうち 1 つを捨てる方が、もう 1 つ状態を持つより安い)。
  - **runtime は「ディスクに何があるか」を推定せず観測から始める**。ただし *claim* と *observation* は別物で、混同すると逆向きに壊れる: 読めない marker は fail-safe 規則で `Lost` を*主張*するが、それは「バイトを読んで確かめた」ではない。`read` は両方を返し (`MarkerObservation { breach, confirmed }`)、`marker_on_disk` に載るのは `confirmed` な観測だけ — でないと runtime が `flushed = Some(Lost)` を信じ、以後の照合がすべて skip し、生きた `Unflushed` witness を昇格させる者がいなくなる。また `deletion_pending_checkpoint` は台帳だけでなく `session` クレームにも seed する: 台帳と claim が「何が未解決か」で食い違うと、照合が desired=None を計算してまだ誰も永続化していない witness を unlink してしまう。`MarkerClaims::flushed` は `OpenReport::marker_on_disk` で初期化する — `None` は「ディスクは空」という積極的な主張であり、撤回の unlink に失敗した起動や promotion の書き込みに失敗した起動はそれを裏切るバイトを残す。特に promotion 失敗は、メモリが `Lost` を持つ一方でディスクに*抑止可能な* `Unflushed{seq}` が残るので、後続の checkpoint がその witness を満たして「まだ負っている報告」を黙って撤回しうる。観測から始めることで、射影は「ディスクが既に一致している」ときだけ skip でき（健全時は毎回 skip = syscall ゼロ）、一致していないときは再表明が自然に retry になる。なお `flushed` は主張ではなく観測なので、全消去は `session` だけを畳んで `flushed` は畳まない — 消去はファイルを消滅させないため。
  - **消費は行が描画された時点ではなくクリック時点**。`menu()` は行を組み立てるだけで ack しない。`bootstrap()` は IMKit の probe 起動でも走りメニューを出さないので起動時 ack は論外だが、**メニューの構築自体も配信の証拠にならない** — IMKit は表示せずに `menu()` を呼ぶ（実測: 誰も触っていない再起動の 4 秒後に記録が消費された）。人がその行をクリックしたことだけが配信の証拠になる。ack は台帳を見て（当セッションの raise があれば消さない）、wal mutex を `try_lock` で取る（main thread を塞がない。取れなければ次回のクリックに持ち越す＝安全側）。**行を出し続けるかは ack の成否ではなく「エンジンがまだレポートを負っているか」という単一述語**が決める — ack が完了できなかった場合も、commit point 前に失敗した全消去も、どちらも「負ったまま」であり、同じ問いが両方に答える。
  - Swift は latch する `EngineInitFailure.historyDeletionLost` に落とす — **ディスクの回復では撤回されない**過去の事実なので runtime 行ではない（runtime 行はディスク自身が撤回する）。行を退役させるのは 2 つのユーザー操作だけで、どちらもディスクの回復ではない: **確認**（クリック → `ack_open_report()`。主張は真のまま「配信済み」になる）と**全消去**（主張が*偽*になる — marker は消えており、行はもう存在しない項目の再削除を促してしまう）。両方とも `EngineControlService.retractRowIfSettled()` を通り、行を出し続けるかは「エンジンがまだ負っているか」という単一述語が決める。
  - **閉じない障害クラス**: marker は checkpoint と同じディレクトリに書くため、ディレクトリ全体が書けない障害（読み取り専用ボリューム / EACCES / 親削除）では marker も書けず報告不能。ENOSPC・特定ブロックの EIO のように checkpoint 固有の失敗が対象
- **オフラインツール経路**: `UserHistory::open` / `open_with_wal` は無副作用・厳格エラーのまま（監査ツールが稼働中 IME のファイルを rename しない）。checkpoint に `wipe_pending` があれば WAL は再生しない

### 退避

容量超過時、`frequency × decay(last_used)` のスコアが低いエントリから削除。退避はメモリからのみ消す操作であり、落としたエントリは次の compaction が checkpoint を書き直すまでディスクに残る。そのため退避したキーは `DurableResidue` に記録され、削除の no-op 判定に反映される（§個別削除）。

### コミットログ（診断用）

変換確定イベントを JSONL で checkpoint と同じディレクトリ（`commit-log.jsonl`）に追記する（全セッション共有の Mutex で直列化）。identity な auto-commit（surface == reading）は学習はしないがログには載る（受容率の分母を欠かさないため）。対象は候補リストからの変換確定のみで、変換判断を伴わない確定（生かなの overflow commit、ABC パススルー、snippet 展開、フォーカス喪失時の `settle_unconfirmed`）は含まない。1 行 = 1 変換確定: `t`（epoch 秒）/ `reading` / `surface` / `rank`（確定時の選択候補 index。0 = top-1 受容、>0 = 手動選択 = 変換ミスの一次signal）/ `top1`（rank>0 のときのみ、その時の top-1 surface）/ `auto`（auto-commit 由来のときのみ true）。ローカル専用の診断データで、lextool によるオフライン集計（実使用 top-1 受容率の推移、ミス頻度）に使う。`lextool replay-commit-log` はこの節を読み取り側の契約とする（行の書式の所有者は lex_engine で、lex-cli からは依存できない。ファイルハンドルと clear 世代は lex-core の `CommitLog`）。`scripts/replay-window.py` も replay と同じ行の判定で撤回条件の窓を切る（食い違えば自分で失敗する）。フィールドを変えるときは三者を直す。履歴 `clear()` で一緒に削除され、消去が終わるまで（失敗した時は、次の起動か `clear` が終わらせるまで）新しい行も書かれない（§保存）。**clear 世代**: `clear()` は commit-log を消す区間（世代の加算と unlink / truncate は同じ mutex の 1 区間）で世代を進め、append は世代つきの `PendingLines` でしか書けず、世代の比較は append の mutex 下で行う。確定の世代は、WAL frame を作る確定では wal ロック下で、frame の無い確定（`learn == false` のみ）では log 行の組み立て後に読む。つまり clear は wal ロック（frame の無い確定は世代読みの時点）で確定と線形化され、**clear より前に世代を読んだ在途の行は clear の後に書かれず捨てられる**（その確定の学習が clear で消えるのと同じ運命）。clear より後に世代を読んだ確定の行は残る。ロック順は wal → commit_log の一方向。書き込み失敗は警告ログのみ（確定経路を壊さない）。

## ユーザー辞書

ユーザーが手動登録する単語辞書。`Dictionary` trait を実装し、`CompositeDictionary` のレイヤーとして統合。

- **データ構造**: `RwLock<HashMap<String, Vec<UserEntry>>>`（reading → entries）
- **POS ID**: 1852（名詞,一般）、cost: -1（システム辞書より常に優先）
- **形式**: LXUW（マジック `LXUW` + version 1 + bincode）。LXUD と共有する persistence primitive で耐久アトミック書き込み（tmp + `sync_all` + rename + 親 dir fsync（best-effort・log-only））。読み込みは alloc 上限（`with_limit`）つきで巨大 alloc を防ぐ。フォーマットは CRC なし・単一ファイル・WAL なしのまま（数十エントリ・明示 `save` 駆動のため最小ハードニングに留める、design §9）
- **場所**: `~/Library/Application Support/Lexime/user_dict.lxuw`
- **操作**: `register` / `unregister` は write lock、`Dictionary` trait（lookup / predict 等）は read lock
- **起動時（エンジン経路）**: `UserDictionary::open_recovering` — 破損（マジック / version / bincode / 長さ）は `.corrupt-<epoch>` へ隔離（直近 3 個保持）して空辞書で継続 + report 記録。破損ファイルが残存して毎起動 throw し登録語が永久に失われる経路を塞ぐ。Err は EACCES 等の環境障害と、名前の行き着く先が通常ファイルでない時（FIFO・directory。symlink は追う）
- **オフラインツール経路**: `UserDictionary::open` は無副作用・厳格エラーのまま（CLI の監査ツールが稼働中 IME のファイルを rename しない）
- **CLI**: `dictool user-dict add/remove/list`

## 設定の外部化

### settings.toml

`default_settings.toml`（`include_str!`）+ OnceLock パターン。カスタム: `~/Library/Application Support/Lexime/settings.toml`（完全置換）。

| セクション | パラメータ |
|---|---|
| `[cost]` | segment_penalty, mixed_script_bonus, katakana_penalty（全カタカナのセグメントと、入力した数字の直後に形成された Latin 単位の script 価格 — 外来表記 2 種を同じ値で動かす。上げると両方の価格が同じだけ上がる）, pure_kanji_bonus, latin_penalty（Latin を含むセグメントの penalty。入力した数字の直後に形成された Latin 単位を除く）, unknown_word_cost |
| `[reranker]` | length_variance_weight, te_form_kanji_penalty, single_char_kanji_penalty |
| `[history]` | boost_per_use, max_boost, half_life_hours, max_unigrams, max_bigrams |
| `[candidates]` | nbest, max_results, max_cost_gap（履歴前 #1 からのコスト差の上限。4000 未満は 4000 として働く。`i64::MAX` で無効化。省略時は既定値。数字・カタカナの方針価格はこの値に依らない） |
| `[snippets]` | trigger（スニペットモードのトリガーキー。省略時は表ごと省いた時も既定の `ctrl+shift+/`、空文字で無効）, variables（`$name` 展開用のユーザー定義変数） |
| `[keymap]` | key_code = ["normal", "shifted"]（オプショナル、デフォルト: 10→]/}, 93→\\/\|） |

struct のどのフィールドも読まないキー（退役した設定・typo・新しい版のキー）はファイルを reject せず受理して無視し、TOML のキーパス（`section.key`。bare key で書けないキーは引用付き）で WARN を出す（値の型は問わない）。WARN の経路は keymap と同じ `settings_load_warnings`（§キーリマップ）。検出はデシリアライズの 1 か所（`config_toml::parse` の `serde_ignored`。romaji.toml と共通）で行い、どの深さのキーも struct が読まなかったものとして拾うので、受理するキーの一覧は struct にしか書かれていない。例外は `[snippets.variables.<name>]` の中（internally tagged enum は serde が先に buffer するため見えない）で、そこの余分なキーは WARN なしで無視される。

形は正しいがエンジンが使えない数値もファイルを reject せず、使える値に置き換えて同じ経路で WARN を出す（ファイルは書き換えない）。上限を超えた値は上限に、NaN は既定値になる。置き換えは `parse_settings_toml` の 1 か所（`replace_unusable_values`）で行う。負の値、正の値が要る項目の 0、型に収まらない値（`unknown_word_cost` は i16 なので 32767 超）は従来どおりファイル全体を reject する。

| 対象 | 上限 | 理由 |
|---|---|---|
| `[cost]` の `unknown_word_cost` 以外、`[reranker]` の全項目、`boost_per_use`、`max_boost` | 10^9（`MAX_COST_KNOB`） | i64 のコスト計算が桁あふれしない |
| `nbest` | 100（`MAX_NBEST`） | N-best 探索が hot path を止めない |

`half_life_hours` は NaN だけが対象で、`inf` は「減衰なし」として有効。`max_results` / `max_unigrams` / `max_bigrams` / `max_cost_gap` は大きくても害が無いので上限を持たない。

カスタム設定は最初の `settings()` より前にだけ入る。後から `init_custom` を呼ぶと `AlreadyInitialized` エラーになる（romaji.toml も同じ）。

`mise run settings-export` でデフォルトをエクスポート。`dictool settings-validate` で検証。

### romaji.toml

`default_romaji.toml`（306 エントリ、`include_str!`）+ OnceLock パターン。カスタム: `~/Library/Application Support/Lexime/romaji.toml`（完全置換、マージなし）。

`[mappings]` の外にあって読まれないキー（typo など）は、settings.toml と同じくファイルを reject せず、キーパス付きの WARN を出す（`romaji_load_warnings`、`dictool romaji-validate`。検出は settings と共通の `config_toml::parse`）。`[mappings]` の中のキーはすべて利用者のデータとして読むので対象外。

読み込めなかった settings.toml / romaji.toml は、それぞれ組み込みの既定で動作を続け、入力メニューに 1 行ずつ出す（詳細は NSLog）。両方とも `CustomConfig`（Swift）の 1 つの経路で読む。

`mise run romaji-export` でデフォルトをエクスポート。`dictool romaji-validate` で検証。

## アクセシビリティ

### VoiceOver 候補読み上げ

`CandidatePanel` が候補選択時に VoiceOver アナウンスを発行する。

- `NSWorkspace.shared.isVoiceOverEnabled` で VoiceOver の有効/無効を確認
- 有効時、`NSAccessibility.post(notification: .announcementRequested)` で「候補テキスト index/total」形式を読み上げ
- 優先度は `high` に設定し、他のアナウンスに割り込み

## 開発フェーズ

### Phase 1: MVP — **完了**

macOS で動作する最小限の IME を構築。

- InputMethodKit スケルトン IME
- ローマ字→かな変換（Trie ベース）
- Rust エンジン + FFI ブリッジ
- Mozc 辞書による基本検索
- 結合: ローマ字→かな→辞書検索→候補表示→確定

### Phase 2: 予測変換 — **完了**

リアルタイム予測入力と高精度変換。

- 予測候補のリアルタイム表示（prefix search）
- ラティス構築 + Viterbi 最小コスト探索
- 候補確定の操作体系（Space / Enter / Tab / 数字キー）

### Phase 3: 学習機能 — **完了**

ユーザーの入力パターンに基づく適応的なランキング。

- ユニグラム + バイグラム学習（時間減衰付き）
- Reranker による学習ブースト適用
- 候補リストの並び替え（学習済みエントリ優先）
- 学習済みサーフェスの候補上位注入
- ローカル保存（LXUD + WAL 形式、アトミック書き込み）

### Phase 4: Speed of Thought — **完了**

思考の速度で日本語を書ける開発者向け IME を目指す。

**1発目精度の向上**

- 学習収束の高速化（`BOOST_PER_USE` を 3000 に引き上げ、frequency 5 で最大ブースト到達）
- バイグラム活用の強化（直前の文脈を変換精度に反映）

**リアルタイム変換表示 + 句読点自動確定**

- マークドテキストにひらがなをリアルタイム表示（候補選択時のみ変換結果を表示）
- 句読点入力で直前の変換を自動コミット＋句読点を直接挿入
- Enter で index 0（Viterbi #1）も学習付きで確定
- Escape はひらがなで確定（IMKit の制約: Escape 後に `commitComposition` が呼ばれる）

**キーリマップ**

- `settings.toml` の `[keymap]` セクションで keyCode → 文字のリマップを定義
- デフォルト: keyCode 10 → `]`/`}`、keyCode 93 → `\`/`|`（JIS キーボード対応）
- かなモード: リマップ後のテキストをローマ字 trie・通常入力パスに通す（trie マッチしない文字は直接確定）
- ABC モード: 直接確定

**候補パネルのカーソル追従**

- 候補パネルをマークドテキスト末尾（入力カーソル位置）に追従させる
- composedKana を長く保持する方針と整合させ、視線移動を最小化

**Predictive モード**

- Viterbi base + bigram chaining による予測変換
- `ConversionMode` enum（Standard / Predictive）で切替可能
- 設定 UI（開発者タブ）で切替（再起動必要）
- Tab キーで予測候補を確定

**アーキテクチャ改善**

- UniFFI proc-macro バインディング（手動 C FFI 全削除）
- ワークスペース分割（lex-core / lex-session / lex-cli）
- 非同期内部化（AsyncWorker: 候補生成を Rust ワーカースレッドで実行）
- イベント駆動 FFI（LexKeyResponse + LexEvent enum）
- セッション責務分離（composing / commit / auto_commit / response）
- ローマ字・設定の TOML 外部化
- Dictionary trait 統一 + CompositeDictionary
- ユーザー辞書（LXUW 形式、CompositeDictionary レイヤー）
- WAL 付き学習履歴
- Rewriters（カタカナ / ひらがな / 数字候補追加）

### Phase 5: 設定 UI — **完了**

ユーザーが設定を変更できる SwiftUI ベースの UI を追加。

- メニューバーの Lexime アイコン右クリック → 「設定...」でアクセス
- **ユーザ辞書タブ**: 単語の一覧・追加・削除（LexEngine FFI 経由）
- **開発者タブ**（`UserDefaults` `developerMode` フラグで表示制御）: 変換モード切替、romaji.toml / settings.toml テキストエディタ（保存・再読み込み・デフォルトに戻す）
- `NSHostingView` + activation policy 切替（`.accessory` on open / `.prohibited` on close）で Dock アイコンなし
- 「Lexime を再起動」ボタンで設定変更を即座に反映（`exit(0)` → macOS 自動再起動）

### Phase 6+ (今後)

- ニューラルリスコアリング: GGUF ニューラルモデル（azooKey/Zenzai 方式）で Viterbi N-best をリスコアし変換精度を向上（IME 統合は速度課題のため未定。lex-core の実験モジュール（candle ベース、`--features neural`）は削除済み — candle が展開 API に脆弱性のある zip 7.x を必須で引き込み、zip ≥ 9 を許さなかったため。再検討するのは、accuracy コーパスで Viterbi N-best に正解があるのに top-1 に上がらない失敗が reranker の調整で直らないと計測できた時。その際は zip のセキュリティ下限（正典は `engine/crates/lex-cli/Cargo.toml` の要求、現在 9.0.5）を満たして組める推論ライブラリで作り直す。削除前のコードは #380 の base である main の d2e9220 にある）

## ビルド・CI

### mise.toml タスク

| タスク | 内容 |
|---|---|
| `engine-lib` | universal static library ビルド（x86_64 + aarch64、lipo） |
| `uniffi-gen` | UniFFI Swift バインディング自動生成 |
| `build` | Lexime.app ユニバーサルバイナリのビルド |
| `install` | `~/Library/Input Methods` へコピー |
| `reload` | Lexime プロセスを再起動 |
| `fetch-dict-mozc` | Mozc 辞書データのダウンロード |
| `fetch-dict-symbols` | バンドル記号 TSV の生成（ギリシャ文字・数学記号ほかの記号、SI 接頭辞単独） |
| `fetch-dict-extras` | curated ドメイン TSV の生成（IT / 食 / 地理 ほか、SI 単位の units と日本語名の unit-names） |
| `dict-mozc` | Mozc 辞書バイナリのコンパイル |
| `dict` | 辞書のコピー |
| `dict-clean` | コンパイル済み辞書の削除（次回ビルドで再コンパイル） |
| `conn` | 接続行列のコンパイル |
| `test-swift` | Swift UniFFI ラウンドトリップテスト |
| `test-read-pin` | pin 読み取り (`scripts/read-pin.sh` + ラッパー 4 本) のテスト + mise の全インストールが pin に従うかの検査 + `scripts/jactionlint.sh` の pin と後始末のテスト |
| `test-task-screen` | `scripts/check-task-screen.py` とそのテスト。mise 自身のタスクグラフ（`mise tasks ls --json`、file task 含む）で、build しないと明記された task 以外がすべて `screen` に依存すること、`task.skip` / `task.skip_depends` で screen が飛ばされないこと、`screen` task 自体の定義が変わっていないこと（`sources` / `outputs` / `env` 等なし）、repo の mise 設定が cargo backend の tool（`cargo install` で Cargo.lock 外の crate をビルドする）を使わないこと、claude.yml の bot の `--allowedTools` が screen 済み task の完全一致 `mise run` と読み取り専用の `gh pr view/diff/checks` だけのカンマ区切りであり、permission mode が `acceptEdits`（一覧に無いコマンドを拒否する）であることを検査。claude.yml の他の部分（別 step・action の他 input・env の置き場所）と repo 内の他の Claude Code 設定は読まない（行単位の読み取りは未知の書き方で fail-open するため。レビュー対象）。守るのは「screen なしで task・ルール・tool を足す」通常の編集の漏れで、screen を回避するための編集（Tera・env 上書き・`scripts/screen.sh` 自体の変更等）ではない |
| `test-check-ghsa` | GHSA 検査 (`scripts/check-ghsa.py`) のテスト。ネットワーク・cargo・gh なしで、実 API の形の fixture (status / ヘッダ / 本体 / 例外) を urllib の opener の層に差し込み、ヘッダ組み立て・ホスト検査・リトライ・4xx 打ち切り・Link 追跡は本番コードのまま検証する。GHSA のみ検出 (reviewed / malware) / RustSec 参照・withdrawn の除外 / ignore の字句解析 (文字列・コメント内の id を拾わない) / 未使用 ignore の warning / 複数 crate の帰属 (除外分は照会しない・ペアごとに 1 回) / 429・5xx・IncompleteRead のリトライ / 404 打ち切り / 他ホストの Link 拒否 / Authorization が unredirected で付くこと / レート制限の文言 / 応答不正で fail / ページングとチャンク分割 |
| `test-check-sources` | screen の source 検査 (`scripts/check-sources.sh`) のテスト。実 cargo ツリー (file:// の git 依存) で、Cargo.lock のキーをインデント・クォートしても git 依存が拒否され、repo 内 cargo config が `include` 経由も含め拒否されるか + quarantine の allowlist 検査 (`scripts/check-quarantine.sh`) のテスト（cargo / curl は stub。一致しない行・読めない行を拒否するか） |
| `compile-swift` | `Sources/` 全ファイルを両アーキで実コンパイル（テストがリンクしないファイルのゲート、#316） |
| `screen` | `scripts/screen.sh`（crates.io 以外の source（Cargo.lock は cargo 自身に読ませる）と repo 内の cargo config（依存の取得元を変え得るため一律）を拒否 + quarantine（どの locked package とも一致しない allowlist 行も拒否） + build.rs ベースライン検査）。build する全 task が直接または depends 経由でこれに依存し、失敗すれば走らない（`test-task-screen` が検査）。1 invocation に 1 回、Cargo.lock が origin/main と一致なら ~0.7s。ローカルでは変更エントリの問い合わせは公開日キャッシュで初回のみ（GitHub Actions と `SCREEN_POLICY_REF` 下では不使用。`scripts/check-quarantine.sh`）。@claude bot の build が通る screen はこれだけ（理由は mise.toml の `[tasks.screen]`）。bot では baseline / allowlist / quarantine の差分基準を main から読む（`SCREEN_POLICY_REF`）ので、build.rs crate や quarantine 例外を足す PR は main にマージされるまで bot の lint / test が落ちる |
| `test` | screen + lint + `cargo test --workspace --all-features --locked` |
| `lint` | screen の後に `cargo fmt --check` + `cargo clippy`（`engine/lint-toolchain.txt` で固定した toolchain。フラグは mise.toml の定義が唯一。CI の lint job と @claude bot もこの task を実行する） |
| `fmt` | screen の後に engine を整形（lint の `--check` と同じ固定 toolchain の rustfmt） |
| `audit` | screen の後に、GHSA 検査（ビルドしないので先頭: malware 版をこの task 自身の `cargo check` より前に検出する。ビルドの防止は screen の責務）→ `--locked` 検証 + cargo-deny（脆弱性・ライセンス。`--workspace` で lex-cli も対象）→ cargo-vet + cargo-machete（未使用 deps）。GHSA 検査の中身（`scripts/check-ghsa.py`: cargo-deny は RustSec しか見ないので、GitHub Advisory API に Cargo.lock の全 crate@version を `type=reviewed` と `type=malware` の 2 種で照会し (unreviewed は対象外)、RustSec を参照しない GHSA だけを fail にする。RustSec 参照の判定は `rustsec.org/advisories/RUSTSEC-` か advisory-db 配下の `RUSTSEC-yyyy-nnnn` のみ。withdrawn と RustSec 参照ありは対象外。承認は `engine/deny.toml` の `[advisories] ignore` に GHSA id を置く (手パースの字句解析: 配列要素か `id =` の値だけを拾い、読み漏らしは厳しい側 = fail に倒れる。どの advisory にも当たらない ignore は warning で exit code は変えない)。複数 crate を名指しする advisory は、fail にする分だけ crate@version 単独で再照会して帰属を決める。token は `GITHUB_TOKEN` → `GH_TOKEN` → ローカルのみ `gh auth token` で、api.github.com にだけ unredirected で送る。403/429 で `X-RateLimit-Remaining: 0` なら「レート制限」と匿名かどうかを出して fail。照会に失敗したら fail）。CI の audit job もこの task を実行する |
| `msrv` | screen の後に `cargo check --workspace --locked`（toolchain は `engine/Cargo.toml` の `rust-version`、features は出荷ビルドと同じ `mise.toml` の `SHIP_FEATURES`、targets はデフォルト。CI の msrv job もこの task を実行する） |
| `log` | ログストリーミング |
| `trace-log` | トレース JSONL ストリーミング |
| `icon` | アイコンアセット生成 |
| `clean` | ビルド成果物の削除 |
| `explain` | 変換パイプラインの説明出力。`-n` の既定は `[candidates] nbest`（本番が候補列を作る N-best 数。`after_rerank` は計測の正式列挙の入力なので、この n の列でなければ本番の列ではない）。`--surface` は n を 20 以上に広げて取り、`--json` のトップレベル `n` が実際に使った値。`--json` では各経路に `origin`（分節を作った段）・`priced_by`（価格を付けた段）・`model_cost`（未 group の分節での、特徴量を足す前の Viterbi 価格）・`price_clamp`（model 以外の価格が model_cost + 特徴量からどれだけ動いたか — 提示の clamp や方針）・`repriced`（`priced_by != origin`）・`single_kanji_segments`（group 前の分節のうち読み 1 文字で漢字を含むもの全部、接続行列なしでは空。`role` と、1 文字漢字罰則の述語に当たるか `penalised` — 重みに依らず辞書の複合語免除込みで判定。その経路の価格に罰則が入ったかではない: 単独経路・Override の価格・かな救済は特徴量で値付けせず、提示の価格は clamp で動く (`price_clamp`)。一覧は述語の記録で、罰則の値は分節の行の `single_char_kanji_penalty`。text 出力では `1-char kanji (ungrouped)` 行）を出し、コスト差 admission で落ちた経路を `dropped_by_cost_gap`（text では `Dropped by cost gap`）に gap 順で出す。各経路の分節（group 後の行）に、列ごとに未 group の分節で作った値を行の構成分節で足した値を出す: rerank 系 (出所は features) の `script_cost`・`te_form_kanji_penalty`・`single_char_kanji_penalty`（重み込み、te-form は て/で の次の漢字を含む分節の行、1 文字漢字は判定された分節の行）と、model 系 (出所は `score_path` の項) の `word_cost`・`segment_penalty`（機能語は半分）・`connection_cost`（行の先頭に入る遷移 + 行内の遷移、最終行は EOS への遷移も含む）。分節に分けられない length variance は経路の `length_variance_cost`。不変条件: 行の rerank 系 3 列の和 + `length_variance_cost` = `rerank_delta`、行の model 系 3 列の和 = `model_cost`。価格に入っていない列は null（text では `—`、0 とは別）: rerank 系は特徴量が最終価格に入っていない経路（価格を付けた段 `priced_by` が rerank でも提示 (KanjiVariant・PartialHiragana) でもない、または rerank が価格を付けなかった単独経路: Numeric / Katakana / かな救済が価格を決めた経路は、分節が lattice のものでも null）、model 系は `model_cost` が null の経路。記号の配置が足した経路は `origin` / `priced_by` が `symbol` で、cost 列（model 系・rerank 系）と `model_cost` / `price_clamp` は null、`admission_gap` は null（免除）。トップレベルの `symbol_placement` は記号の配置の記録（読みごとに 1 件、足さなければ null。`surfaces`（行順）・`position`（母集団での p = 先頭の記号の位置、残りは続く）・`skipped`（飛ばした候補数）・`population`（母集団の大きさ）・`price`（写した価格）・`copied_from_identity`（写し元がかなか）。text では `Symbols placed`）。トップレベルの `after_rerank` は Model 段の最後（提示と記号の配置の後・履歴の前・admission の前）の列を (`surface`, `viterbi_cost`, `origin`, `priced_by`, `is_identity`) で出し、lextool の `explain --json` は `stage3_predictions`（標準モード候補列の段 3 = 予測が、重複除去前に使った列: `reading`・`surface`・`cost`、履歴があれば履歴順に並べ替え・切り詰めた後）も出す。各経路の `viterbi_rank`（`viterbi_nbest` の出力順 = 表記の重複排除後の位置。Viterbi 由来で model 価格の経路だけ、他は null）も出す。あわせて `max_cost_gap`（設定値）・`cost_gap_bound`（実際に効く上限 `max(max_cost_gap, 4000)`）・`cost_gap_anchor`（gap の基準 = 履歴前 #1 の価格）を出す。数字・カタカナの経路には `policy_price`（Override 段が書いた方針: `rule` = katakana_fallback / numeric_fallback / numeric_compound / counter_compound / counter_fallback、`base` = anchor、`cost_offset`。`final_cost + history_boost` = `base` + 方針のオフセット + `cost_offset`）を付け、記録と最終経路が食い違う表記を `policy_price_inconsistent` に出す（パイプラインの bug。整合していれば空）。fallback が同じ表記の経路を見つけて何もしなかった表記は `policy_skipped`、各経路の admission の判定（価格で残したときの履歴前の差、先頭・免除・方針価格は null）は `admission_gap`。 |
| `snapshot` | 変換スナップショット生成（N-best。Standard モードの本番候補列は `lextool snapshot --candidates`、Predictive モードは `--predictive` を直接呼ぶ（Predictive は履歴の bigram でしか差が出ないので `--history` と併用） — task は引数を渡さず出力先も N-best 用に固定） |
| `diff-snapshot` | スナップショット差分比較（N-best。候補列同士の比較は `lextool diff-snapshot --candidates` / `--predictive` を直接呼ぶ。種別の違うファイルはエラー） |
| `test-unit-entries` | ビルド済み辞書（`dict` が書いた `engine/data/lexime.dict`）の SI 単位・接頭辞のエントリの検査（`dictool check-units`、`testcorpus/unit-symbol-readings.txt` の読み集合が基準）。各単位の (読み, 表記) が辞書にちょうど 1 つで助数詞 id であること、cost が `c_ref + 順位` であること、導出 10 読みの c_ref がビルド済み辞書の各語の最安エントリから再計算した値と一致すること、接頭辞の表記が 記号,アルファベット の id であること、導出 10 読みの日本語名が辞書にちょうど 1 つで 名詞,一般・cost が導出値であること、`unit-names.tsv` の (読み, 表記) の集合が `derived` 行の集合と一致すること、Mozc のソースにその日本語名が無いこと、symbols / extras の全 id が `num_ids` 未満であること。pin の id.def・mozc-raw・symbols-raw・extras-raw のどれかが無ければ skip せず fail する。`accuracy` が依存するので CI の accuracy ジョブで走る |
| `accuracy` | 変換精度テスト（accuracy-corpus.toml）。top-1 は本番の 2 つの幅（候補待ちの同期 1-best / 本番候補列の #1）を一様に判定し（どちらも期待値でなければ top1、片方だけ違えば width。`width_issue` は 1 幅だけ名指しで免除）、`[cases.window]` で本番候補列の上位 n 件に入る・入らない候補を検査する。`test-unit-entries`（`dictool check-units`）に依存し、`data/mozc-raw` / `data/symbols-raw` / `data/extras-raw` が必要で、無ければ skip せず fail する |
| `accuracy-history` | 履歴込み変換精度テスト（accuracy-corpus-history.toml） |
| `history-audit` | 学習履歴を素のエンジン top-1 と突き合わせて監査。`hist_top1` / `history_fixed` は 1-best（履歴あり 30）の母集団で測る |
| `replay-commit-log` | コミットログの手動選択（rank>0。`--all-ranks` で rank 0 の行も含む全選択 — 窓の行範囲は同じで選択だけが変わる。既定の出力は不変）を現在のエンジンで再生し、選択された候補の頁 1 在否・順位・1 位とのコスト差を件数だけで集計。コスト差の分布は全選択と、admission が価格で判定した選択だけ（`admission_gap_hist`: admission 自身が「価格で残した」と記録した経路を、admission が測った差（履歴前・anchor から）で数える。先頭・確定済み・かな・数字・カタカナの方針価格は入らない。`max_cost_gap` で動くのは床 4000 より上の bin だけ。`--history` では学習済みが先頭を取ると rerank best が差 0 で入る）の 2 形で出す。選択の 1 位とのコスト差は 3 区分: `gap_hist`（N-best の経路があり差が 0 以上）・`gap_below_top`（差が負、下記）・`gap_no_path`（N-best に経路が無い = lookup / 予測 / 注入だけの選択）。記号の経路（所有者 symbol）の選択はどの区分にも入れず `gap_symbol` に数える（価格は写しなので差は人工値。特に再訂正の計数 `gap_below_top` に混ぜない）。1 位より安い選択（`< 0`）は別に数える — 学習済みの #1 を避けてそれより安い表記を選んだ行（再訂正）。学習済みかどうかは `--history` の履歴で決まるので、再訂正を数えるときは窓（`--from-line`）の開始時点の履歴を凍結したコピーを渡す（現在の履歴では選び直した表記も学習済みになり、0 件になる）。候補列の各表記を「列に入れた段」(所有者: N-best 経路はその価格を決めた段 `priced_by` = model / 表記ゆれの提示 (KanjiVariant・PartialHiragana) / かな救済 / 数字 / カタカナ / 記号、それ以外は学習済み注入 / かな / 予測・lookup) に分け、選択と頁 1 枠 (選択ごとの窓で数える) を所有者別にも集計する。`--from-line N` は 0 始まりの行番号 N 以降だけを再生する（行番号は絶対のままなので、baseline の同じ窓の行と突き合わせる。ログ末尾を超える N は打ち間違いとしてエラー。窓つきの `--emit-baseline` は後の全体比較を誤らせるので拒否する）。`--emit-baseline` / `--baseline` で変更前後の消失・降格を比較（`--all-ranks` の有無が違う baseline は選択の集合が違うので拒否する。baseline は行番号・時刻・順位のみ。読み・表記は含まないが、時刻は訂正のタイムラインなのでローカルに留め PR / issue に添付しない）。行番号と時刻 (秒) で突き合わせるので、clear して書き直したログも区別するが、同じ行番号の行が旧ログと同じ 1 秒内に書かれた場合だけは区別できない（内容由来のキーは baseline に個人入力を持ち込むので使わない）。再生は標準モードの候補列に対して行う（予測モードでの選択も標準モードの列で数える）。`--app-dir` でアプリのデータディレクトリの user_dict を重ね settings.toml を読み、アプリと同じ構成で再生する。ディレクトリは存在しなければならない（打ち間違いで未学習・既定の構成を測らないため）。ファイルが無ければアプリ同様に使わない（新規インストールと同じ）。読めない・不正ならアプリと同じく使わずに続行し、警告を出す（破損 user_dict はアプリなら隔離するが、ここではユーザデータに触れない）。mise タスクは既定で `--app-dir` を渡す。学習履歴はこれらの選択そのものから学んだものなので既定では渡さず、学習済みエンジンを測るときに `--history` を足す。`--history` では、選択を開いた履歴での学習済み（この読みと表記の boost > 0）で分け、件数と、消失・降格のうち学習済みの分も出す（履歴は容量上限で古い語を evict するので、ログの選択がすべて学習済みとは限らない）。同じバイナリの `max_cost_gap` 最大・同じ履歴のコピー・同じ `--now` を baseline にした学習済みの消失 + 降格は、admission の免除のふるいになる（誤って落とした学習済みの表記は注入が列に戻すので、欠陥は消失ではなく降格に出る）。証明ではない: 上の経路も一緒に落ちれば順位は下がらず 0 のままになり得るし、免除が正しくても、admission が残した経路に依存する後段が学習済みの表記を動かし得る。0 でない行は、その表記が `explain` の `dropped_by_cost_gap` に出れば免除の欠陥。システム辞書だけで測るときは lextool を直接呼ぶ。`--settings`（全サブコマンド共通、`--app-dir` とは排他）は明示指定なので、読めない・不正なら失敗する。どちらもどのコマンドの処理よりも先に読む。読めない行（追記途中の末尾など）は件数だけ数えて飛ばす。個人の入力内容は `--verbose` の stderr にしか出さない |
| `bench` | criterion ベンチマーク |
| `romaji-export` | デフォルトローマ字テーブルを `~/Library/Application Support/Lexime/romaji.toml` にエクスポート |
| `settings-export` | デフォルト設定を `~/Library/Application Support/Lexime/settings.toml` にエクスポート |

`lextool` は全サブコマンド共通の `--now <epoch>`（Unix 秒）で、学習履歴の減衰の基準時刻（履歴を開くときの容量 evict の採点を含む）を指定できる。省略時は起動時に壁時計を 1 回読む。`dictool` にも同じグローバル `--now` があり、`convert --history` が使う。同じ `--now` で走らせれば、時間を置いても snapshot / explain / accuracy / replay-commit-log / history-audit の出力が一致する（accuracy の corpus `[[history]]` の seeding も同じ値）。replay-commit-log は全行をこの値で再生する（行の `t` ではない）。`--now` は減衰の基準時刻を決めるだけで、その時点の履歴を再現しない — それより後に記録された学習も含まれ、減衰なし（経過 0）として数えられる。過去の状態は凍結コピーで再現する。

`lextool widths`（mise タスクではなく lextool のサブコマンド）: 本番の 2 つの幅（同期 1-best / 候補列の #1）を並べて出す。幅ごとの母集団・先頭経路（origin・`priced_by`（記号の配置の経路は Symbol）・履歴ブースト・Viterbi 順位）・cost model の経路集合と、候補列 #1 の出どころと #2 の表記（`standard_top.source` / `second`: N-best の i 番目 / かな昇格 / 注入 / …）。1-best の #0 と候補列 #1 の表記ごとに、両幅の最終列でのその表記の経路（`origin`・`priced_by`・最終価格・履歴ブースト・分節数。無ければ null。句読点入力は候補列側を null）を `surfaces` に添える（割れの表記を他方の幅がどう価格付け・分節しているか）。`list_top_in_one_best_set` は「1-best が候補列側 explain の #0（`list.top`）の表記を model 経路として作ったか」で、model 経路と Override 段（数詞・カタカナ）の経路を、価格の持ち主に依らず表記で判定する（Model 段の提示・救済・記号の配置が作った、または価格を付けた top と、句読点入力は null）。`surfaces` の候補列側は explain の N-best の経路で、注入・かな昇格など N-best の後に本番が足す表記はその N-best に無ければ null。`--now` は両幅に、`--now-list-offset` は候補列側だけに足す（秒境界の感度）。入力は読み 1 つか `--input`（1 行 1 読み）、`--json` で 1 読み 1 行

### CI

`.github/workflows/ci.yml`:

- **トリガー**: push to main + pull_request
- **パスフィルタ**: `dorny/paths-filter` で変更コンポーネントを検出し、不要なジョブをスキップ

| ジョブ | 環境 | 条件 | 内容 |
|---|---|---|---|
| `changes` | ubuntu-latest | 常時 | パスフィルタ検出（core / session / ffi / cli / corpus / swift） |
| `screen` | ubuntu-latest | 常時 | `scripts/check-sources-test.sh` と `scripts/check-ghsa-test.sh`（GHSA 検査のテスト。入力が他のフィルタに無いので `audit` ではなくここで無条件に走らせる）の後に `scripts/screen.sh`（crates.io 以外の source（Cargo.lock は cargo 自身に読ませる）と repo 内の cargo config（依存の取得元を変え得るため一律）を拒否 + quarantine（どの locked package とも一致しない allowlist 行も拒否） + build.rs ベースライン検査）。cargo を呼ぶ全ジョブをこれが gate する。検査の追加はスクリプト側に（呼び出し元はスクリプト冒頭に列挙） |
| `task-screen` | ubuntu-latest | 常時 | `scripts/check-task-screen-test.sh`（上表の `test-task-screen`。build する全 mise task が `screen` に依存し、bot がそれ以外の build を許されていないこと） |
| `read-pin` | ubuntu-latest | 常時 | `scripts/read-pin-test.sh`（Mozc SHA が #332 以前の読み取りと同一バイトであること、mise の全インストールが `mise.toml` の `min_version` に従うこと、jactionlint の pin が読めてダウンロード先が残らないこと、claude.yml の sha256 が pin の linux-x64 バイナリのものであることも検査） |
| `lint` | ubuntu-latest | Rust 変更時 | `mise run lint`（上表の `lint` task） |
| `msrv` | ubuntu-latest | Rust 変更時 | `mise run msrv`（上表の `msrv` task。screen を再度通すので全履歴 checkout） |
| `test-core` | ubuntu-latest | core 変更時 | `cargo test -p lex-core --features trace` |
| `test-session` | ubuntu-latest | session/core 変更時 | `cargo test -p lex-session --features trace` |
| `test-engine` | ubuntu-latest | core/session/ffi 変更時 | `cargo test -p lex_engine --features trace` |
| `test-cli` | ubuntu-latest | core/cli 変更時 | `cargo test -p lex-cli` |
| `accuracy` | ubuntu-latest | core/cli/corpus 変更時 | `mise run accuracy` + `mise run accuracy-history`（Mozc スナップショットは `mozc-pin.txt` で固定。各 task が screen を再度通すので全履歴 checkout） |
| `audit` | ubuntu-latest | core 変更時 | `mise run audit`（上表の `audit` task。screen を再度通すので全履歴 checkout） |
| `swift` | macos-latest | engine または Swift 変更時 | `mise run compile-swift && mise run test-swift`（`uniffi-gen` 経由で screen を再度通すので全履歴 checkout） |

Rust ジョブは `Swatinem/rust-cache@v2` を使い、多くは `shared-key: engine` を共有する（`msrv` と `lint` は使う toolchain の版をキーに含める、`accuracy` は release プロファイルのため専用キー、`screen` は意図的にキャッシュなし）。理由は各ジョブのコメント参照。

mise を使うジョブ（`lint` / `msrv` / `accuracy` / `audit` / `swift` / `read-pin` / `task-screen` / `lint-workflows`、lint-canary の `canary`、audit-canary の `audit`）は `.github/actions/setup-mise` 経由で、`mise.toml` の `min_version` と同じ版の mise を入れる（ローカルではその版が下限）。`claude.yml` を含む 4 ワークフローとも `MISE_OVERRIDE_CONFIG_FILENAMES=mise.toml` で `mise.toml` 以外の mise 設定（task を上書きし得る `.mise.toml` / `mise.local.toml` 等）を読まない。@claude bot（`claude.yml`）は同じ版を sha256 とともにインラインで固定し、版と sha256 は常時走る `read-pin` ジョブが pin と突き合わせる。bump 手順は `mise.toml` の `min_version` のコメント。

`.github/workflows/lint-canary.yml`（シグナルであって gate ではない。PR / push では走らない）:

| ジョブ | 環境 | 条件 | 内容 |
|---|---|---|---|
| `canary` | ubuntu-latest | 毎週月曜 + `workflow_dispatch` | `ci.yml` の `screen` と同じ `scripts/screen.sh` を先に通してから、浮動 `stable` で `mise run lint`（`LINT_TOOLCHAIN=stable`、`scripts/lint-canary.sh`）。このジョブが赤 = 判定前に壊れたか、stable が pin より新しくないのに lint が落ちた（pin の古さのシグナルではない） |
| `report` | ubuntu-latest | `canary` が判定を出した時（main のみ） | 追跡 issue「lint pin is behind stable」を 1 件だけ維持: behind / free bump なら open・更新、pin が追いついたら close（`issues: write` はこのジョブだけ）。behind（stable が pin より新しく lint が落ちる）なら issue 更新後にこのジョブが赤 |

`.github/workflows/audit-canary.yml`（シグナルであって gate ではない。PR / push では走らない。#402）:

| ジョブ | 環境 | 条件 | 内容 |
|---|---|---|---|
| `audit` | ubuntu-latest | 毎日 + `workflow_dispatch` | `scripts/screen.sh` を先に通してから main で `mise run audit`（ci.yml の audit job と同じ task・同じ非固定ツール。ci.yml では `core` フィルタに当たる PR / push でしか走らないので、lock に以前からある依存へ後から出た advisory をここで拾う）。失敗したら 60 秒後に 1 回だけ再実行し、その結果を判定とする（一時的な障害で issue を開かない）。判定とログ中の advisory id（形で照合した id のみ）を `report` に渡す。main では判定でこのジョブを赤にせず、dispatch した branch では失敗で赤。赤 = 判定前に壊れた（screen の失敗を含む）。timeout 30 分 |
| `report` | ubuntu-latest | `audit` が判定を出した時（main のみ） | 追跡 issue「dependency audit fails on main」を 1 件だけ維持: 失敗なら open・最終確認 run へのリンク更新、advisory id の集合が変わった時だけコメントで通知、通れば close（`issues: write` はこのジョブだけ。`scripts/audit-canary-report.sh`、issue の特定は lint-canary と共有の `scripts/canary-issue.sh`）。失敗なら issue 更新後にこのジョブが赤。再実行後も続く network / registry の障害も失敗として報告される（run のログで区別） |

> これらの表と上の mise タスク表は**概観**であり正準ではない。正準は `.github/workflows/` 以下と `mise.toml`（`mise tasks --hidden` で一覧できる。hidden task は `lint-toolchain` のように他 task から呼ばれる部品）。齟齬があれば向こうが正 — 書き写しは drift するので、ジョブやタスクの増減をここへ反映し忘れても壊れない前提で読むこと。

## 未決事項

- リリースワークフロー（パブリック化後のタグプッシュによる自動ビルド）
