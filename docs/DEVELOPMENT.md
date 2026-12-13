# 開発メモ

日々の開発・ドッグフーディングで使う手順のメモ。仕様の正は [DESIGN.md](DESIGN.md)、
トレイアイコンの見た目の正は [menubar-design.html](menubar-design.html)、
ポップオーバーとウィンドウの見た目の正は [window-design.html](window-design.html)
(会話ペインのタイポグラフィ・余白の CSS 値は規範 — DESIGN.md §8.39。色はシステム追従)。

## レビュー・検証体制

マイルストーンごとに受け入れる。**順序は固定**で、後の段を先にやらない:

1. **実装エージェント**: 実装 + 自身のテスト(指示書 `docs/tasks/Mx.md` に従う)
2. **spec 突き合わせレビュー**: 遷移表(DESIGN.md §3.4)・決定の記録(§8)・プロトコル契約(§4.2)との整合を確認
3. **独立検証エージェント**(実装者とは別に起動): 実装知識に引きずられないよう、
   **先に spec と指示書だけから期待動作を導出**し、ブラックボックスで検証する
   (daemon を実際に起動して socket に生 NDJSON を打つ、再起動復元、exit code など)。
   実装コードを読むのは最後(テストの網羅漏れ探しのみ)
4. **実機スモーク(所有者)**: dev-reload / dev-install.sh で実機に反映し、目視・実操作で確認する。
   DESIGN.md §6 のとおり、これも完了条件の一部 — 自動テスト緑は完了ではない
5. **main へのマージは 4 が終わってから**。マージ = 公開なので、受け入れが済んでいない変更を main に入れない。
   ブランチの push とプルリクエストの作成は、4 の前でもよい(CI の結果を、実機スモークと並行して得られる。
   public リポジトリなので、ブランチの内容は push の時点で公開される)。
   4 を待たずにマージできるのは、実機で確認するものが無い変更(docs のみ・CI 設定のみ等)だけ

## セットアップ

- **Rust**: `rust-toolchain.toml` でバージョン固定(rustup が自動でダウンロードする)。mise は使わない
- **Swift**: ビルド(`swift build`)は Command Line Tools のみで可(いずれも `app/` で実行)。
  **`swift test` には Xcode 本体が必要**
  (CLT のみの環境では `could not determine XCTest paths` の警告が出るが、ビルドには無害)。
  Xcode を入れたら `sudo xcode-select -s /Applications/Xcode.app/Contents/Developer` で切り替える
- **Swift の警告は 0 件を保つ**。変更後の確認には、警告をエラーにする次のコマンドを使用する
  (1 つ目と 2 つ目は、テストのビルドを含むので Xcode 本体が必要)。

  ```sh
  (cd app && swift build --build-tests -Xswiftc -warnings-as-errors)
  (cd app && swift test -Xswiftc -warnings-as-errors)
  (cd app && swift build -c release -Xswiftc -warnings-as-errors)
  ```

  `swift build` は変更したファイルだけを再コンパイルするので、フラグなしのビルドでは、変更していない
  ファイルの警告が表示されない。1 つ目と 2 つ目のコマンドに同じフラグを指定するのは、フラグの有無が変わると
  全体が再ビルドされるためである。3 つ目のコマンドは、最適化ありのビルドである。最適化の処理だけが出す警告があり、
  最適化なしのビルド(上の 2 つ)では検出できない。インストールとリリースのスクリプト(`scripts/dev-install.sh`、
  `scripts/release/build-release-app.sh`)は、最適化ありでビルドするが、このフラグを指定していない。そのため、3 つ目のコマンドと CI が、
  同じ構成のビルドを、警告をエラーにして実行する

## よく使うコマンド

```sh
cargo build
cargo test

# daemon 単体をログを見ながら動かす(daemon まわりを触るときの手動運用。インストール済みの .app を先に Quit する — 下記「ドッグフーディング運用」)
SHIIBAR_CC_LOG=debug cargo run -p shiibar-ccd -- --foreground

# 別ターミナルからイベント観測(1 イベント 1 行のテキスト。スクリプトと AI が読む場合は --json を付けて JSON の行にする)
cargo run -p shiibar-cc -- subscribe

# テスト・実験用に状態ディレクトリを分離(本物の ~/.local/state/shiibar-cc を汚さない)
SHIIBAR_CC_STATE_DIR=$(mktemp -d) cargo run -p shiibar-ccd -- --foreground
```

## CI

- main への push とプルリクエストごとに GitHub Actions が実行される(`.github/workflows/ci.yml`: macOS ジョブで
  cargo test / clippy(いずれも `--locked`)と swift build / swift test / 最適化ありの swift build(いずれも警告をエラーにする)と cask テンプレートの
  `brew style` 検査、Linux ジョブで cargo-deny(設定は `deny.toml`))
- **push 後の結果確認は、必ずコミット SHA で run を特定する**(プルリクエストでは、ブランチの先頭のコミットの SHA で特定する。
  マージ後の main の run は、main を取得した後の `git rev-parse origin/main` の SHA で特定する)。SHA は**フル(40 桁)が必須** —
  `--commit` に短縮 SHA を渡すとエラーにならず黙って 0 件が返り、「run が無い」と誤診する
  (2026-07-08 実例)。run の登録は push から数秒〜十数秒遅れるので、登録待ちと完了待ちを分ける:

  ```sh
  sha=$(git rev-parse HEAD)   # フル SHA を保証する(手打ちの短縮形を使わない)
  for _ in $(seq 1 20); do    # 登録待ちは最大 5 分(15 秒 × 20)。無限に待たない
    run_id=$(gh run list --commit "$sha" --json databaseId --jq '.[0].databaseId') && [ -n "$run_id" ] && break
    sleep 15
  done
  [ -n "$run_id" ] || { echo "no CI run registered for $sha" >&2; exit 1; }
  gh run watch "$run_id" --exit-status
  ```

  `gh run list --limit 1` で「最新の run」を摑む方法は**使わない**: push 直後は新しい run が
  まだ登録されておらず、直前の push の run を誤って摑む(それを緑と誤報した実例あり。2026-07-07)

## プルリクエストのレビュー

プルリクエストは、作業している Claude Code のセッションから起動するレビュー用のエージェントがレビューする。

1. プルリクエストを作成したら、レビュー用のエージェントを Opus で起動する(変更の大きさにかかわらず同じ)。
   エージェントは、CLAUDE.md、DESIGN.md、差分を読み、指摘のそれぞれを自分で確かめる(周りのコードを読み直す、テストや確認のコマンドを実行する)。
   確かめられない指摘は捨てる
2. エージェントは、`gh api repos/bufferings/shiibar-cc/pulls/<番号>/reviews` で、event を `COMMENT` にした 1 件のレビューを投稿する(承認と変更の要求はしない)。
   本文とコメントは英語で書く(docs/ の外は英語 — CLAUDE.md)。指摘は、変更した行へのインラインのコメントにし、
   どの本文も `[Claude review]` で始める。指摘が無い場合は、`[Claude review] No issues found.` と、確かめた範囲の 1 行を投稿する
3. 作業しているセッションは、指摘のそれぞれを、修正するか、英語で返信する。判断が必要な指摘は、おすすめを付けて所有者に確認する
4. 修正を push した後は、レビュー用のエージェントを再び起動し、1〜3 を繰り返す

CI のすべてのチェックの成功と、レビューの指摘への対応の完了も、マージの条件である(実機スモークとの順序は「レビュー・検証体制」の 5)。

GitHub Actions でのレビュー(`anthropics/claude-code-action` と `code-review` プラグイン)は使わない。
次の 2 つを確かめたためである(2026-12-13、run の実行記録とプラグインのコマンドのファイルで確認)。

- サブエージェントを起動して完了した run と同じ版のプラグインで、サブエージェントを起動せずに数十秒で終わり、`No issues found` を投稿してチェックが成功した run があった。
  実行の内容はログに出ないので、レビューの手順が途中で終わったことをチェックの結果から見分けられない
- プラグインは、Claude のコメントが既にあるプルリクエストをレビューしない。修正の後に、同じプルリクエストをレビューし直せない

## リポジトリ設定と Secrets の運用

リポジトリを clone しても見えない GitHub 側の設定の記録(方針は DESIGN.md §10)。

- **ruleset `protect-main`**(shiibar-cc / homebrew-tap の両方): main への force-push と
  ブランチ削除を禁止。バイパスなし(管理者にも適用)。本当に必要になったら
  Settings → Rules で一時的に無効化する
- **shiibar-cc の `protect-main` は、プルリクエストと CI の成功も必須にする**: main への変更は、プルリクエストの
  マージだけで反映する(直接の push は拒否される)。必要な承認の数は 0 である(メンテナーが 1 人で、作成者は自分のプルリクエストを承認できないため)。
  必須のステータスチェックは、CI の 2 つのジョブ(`test` と `deny`)である。どちらも、すべてのプルリクエストで実行される。
  この 2 つは、GitHub Actions が報告した結果だけを対象にする(ruleset で、報告元を GitHub Actions に指定している)。
  CI を別の仕組みに移す場合は、報告元の指定も変更する。
  CI が失敗している間は、マージできない(偶発的に失敗したテストは、再実行するか、テストを修正する)。
  Dependabot のプルリクエストにも、同じ条件を適用する。
  homebrew-tap の `protect-main` には、この条件を入れない(`bump-cask.yml` が、tap の main に直接 push するため)
- **ruleset `protect-release-tags`**(shiibar-cc): `v*` タグの削除・付け替えを禁止
  (DESIGN.md §8.28「公開後のタグ再利用禁止」の強制)。リリースに失敗したらタグを直すのではなく
  次のパッチ番号で切り直す
- **Dependabot**(shiibar-cc): alerts + security updates が有効。依存の脆弱性が公表されると
  Security タブとメールで通知され、修正版があれば bump PR が自動で立つ(平時は無音)。
  PR は、必須のステータスチェックが成功した後にマージする。
  homebrew-tap は依存が無いので対象外。CI の cargo-deny は、main への push とプルリクエストでしか実行されないので、
  リリース間の無活動期間は Dependabot の常時監視が補完する
- **secret scanning + push protection**: 両リポジトリで有効(public リポジトリの既定)。
  既知パターンのトークンは push 時にブロックされる。ただし `.p12` などのバイナリや任意の
  パスワードは検出できない — 鍵ファイルはリポジトリの外で扱い、使い終わったら消す運用が第一の防御
- **tap リポジトリ(homebrew-tap)は最低 1 コミット必要**: 完全に空(ブランチなし)だと
  bump-cask の checkout が `couldn't find remote ref refs/heads/main` で落ちる
  (v0.1.0 publish 時に実例 — 初期 README コミットを作って再実行で解消。2026-07-09)
- **利用者側の tap trust**: 現行の Homebrew は非公式 tap の信頼要求が**既定で有効**
  (`HOMEBREW_REQUIRE_TAP_TRUST` の default = true)で、未信頼の tap の cask はロード時点で
  操作ごと拒否される — ただし**完全修飾名での操作は明示の同意として通る**(コマンドラインに
  完全修飾名か tap 名があれば trust 不要)うえ、その cask が trust.json に**自動登録**され、
  以後の裸名の list / upgrade もそれで通る(いずれも 6.0.9 のソース
  `Library/Homebrew/trust.rb` の `explicitly_allowed?` / `trust_fully_qualified_items!` と、
  untrust 状態からの実測で確認。2026-07-09)。README の
  `brew install --cask bufferings/tap/shiibar-cc` は完全修飾名なので、事前の `brew trust` は不要。
  なお v0.1.0 移行時(2026-07-09)に「アプリだけ入って symlink・postflight が無い」
  中途半端な状態を一度観測した(発生経路は未特定)。アプリを消して `brew install` し直すことで解消した
- **GitHub Actions の Secrets**(shiibar-cc に 6 つ。名前と用途は release.yml / bump-cask.yml):
  値と鍵ファイルの原本はリポジトリの外で保管し、リポジトリにも会話ログにも配置しない。
  期限があるのは `TAP_PUSH_TOKEN` だけ(fine-grained PAT。対象 = homebrew-tap のみ・
  権限 = contents: write・期限 1 年): **切れると release publish 後の bump-cask が認証エラーで落ちる**。
  対処は GitHub で PAT を再発行 → `gh secret set TAP_PUSH_TOKEN -R bufferings/shiibar-cc`。
  Developer ID 証明書は約 5 年で期限切れ。
  App Store Connect API キーには期限を設定していない(失効は手動)

## hooks の検証

- hooks は Claude Code プラグイン(`plugin/`)として配布する(DESIGN.md §4.1/§8.19)。`plugin/hooks/report.sh` は
  `shiibar-cc-hook <event>` を実行するだけで、`shiibar-cc-hook` は PATH で解決する(`scripts/dev-install.sh` が `~/.local/bin/shiibar-cc-hook` を張る。
  インストールせずに試す場合は、`cargo build -p shiibar-cc-hook` の後に `target/debug/` を PATH の先頭に入れて Claude Code を起動する。
  daemon も同じ作業ツリーのビルドにする — `scripts/dev-reload.sh` または `cargo run -p shiibar-ccd -- --foreground`。`hook` の要求を知らない daemon は、要求を受け付けない)
- **作業ツリーの `plugin/` を読み込ませる(`plugin.json` の version を上げない)**: `scripts/dev-install.sh` は、リポジトリをマーケットプレイスの
  取得先として `shiibar-cc setup --marketplace <リポジトリのパス>` を実行する(DESIGN.md §4.1・§4.4)。このプラグインは、キャッシュにコピーされず、
  作業ツリーの `plugin/` から読まれるので、`plugin/` の変更は、次のセッションの開始(またはセッションの中での `/reload-plugins`)で反映される。
  取得先を GitHub に戻す場合は、プラグインが有効な状態で、引数なしの `shiibar-cc setup` を実行する
- **`dev-install.sh` を使わずに作業ツリーの `plugin/` を試す**: GitHub から入れたプラグイン(brew の版など)は、version が変わるまで
  キャッシュのコピーが使われ続ける(DESIGN.md §4.1)ので、次のコマンドで Claude Code を起動する。

  ```sh
  claude --plugin-dir <リポジトリのパス>/plugin
  ```

  - 渡すのはプラグインのルート(`.claude-plugin/plugin.json` があるフォルダ)の `plugin/` で、リポジトリのルートではない
  - このセッションだけ、作業ツリーのフォルダをそのまま読み込む(コピーしない)。`plugin.json` の `name` がインストール済みのプラグインと同じ
    `shiibar-cc` なので、インストール済みのプラグインは、このセッションでは読み込まれない(その `report.sh` は実行されない)
  - `report.sh` を編集した後は、セッションの中で `/reload-plugins` を実行する
- **実行中の `report.sh` がどちらかを確かめる**:
  - セッションの中で `/hooks` を実行し、`shiibar-cc` のプラグインの hook を選択する。表示されるコマンドの `report.sh` のパスが、
    作業ツリー(`<リポジトリのパス>/plugin/hooks/report.sh`)か、キャッシュ(`~/.claude/plugins/cache/shiibar-cc/shiibar-cc/<version>/hooks/report.sh`)かで判別する
  - hook が daemon に届いているかは、セッションで発話した後に `shiibar-cc doctor` の `last report received at` が新しい時刻になることで確かめる
    (daemon は、何もしなかった `hook` の要求でも、この時刻を更新する — DESIGN.md §4.4)。更新されない場合は、実行中の `report.sh` が
    `shiibar-cc-hook` を実行していない可能性があるので、`/hooks` でパスを確かめ、doctor の `shiibar-cc-hook is on PATH` の行(`hook_path`)と、daemon のバージョンを確かめる
  - hook の実行の詳細は、`claude --debug-file <ファイル>` で起動して、そのファイルで確認できる
- 上記の `--plugin-dir`、`/reload-plugins`、`/hooks`、キャッシュの場所、`--debug-file` は、公式の文書(code.claude.com の CLI reference、
  plugins の「create」「loading」、hooks のページ)で、2026-11-29 に確認した
- 偽装再生: `echo '<hook JSON>' | TERM_PROGRAM=iTerm.app ITERM_SESSION_ID=w0t0p0:<UUID> shiibar-cc-hook <event>`
  (実 Claude Code なしで daemon の遷移を再現できる。ターミナルで実行すると、祖先 walk は `shiibar-cc-hook` 自身の pid と、そのターミナルの tty を取る。
  環境変数は、shiibar-cc-hook が集める 4 つだけが daemon に届く — DESIGN.md §4.1)
- 実ペイロードの採取: hooks を設定した実セッションで対象イベントを発生させ、受信した実 hook JSON を `fixtures/` に保存する
- 要検証リスト(DESIGN.md §7-3): 残る未観測は `elicitation_complete` の実発火と
  `auth_success` 通知(fixtures/README.md — hand-written のまま)
  (`elicitation_*` の意味と `PostToolUseFailure` は実ログで検証済み — 記録は §7-3)

## macOS 権限まわり

- **M2(focus 初回実行時)**: 「オートメーション(対応ターミナルの制御)」の許可ダイアログが出るので許可する(iTerm2 / Terminal.app / Ghostty のそれぞれで、最初に操作するときに 1 回)。
  誤って拒否した場合: システム設定 → プライバシーとセキュリティ → オートメーション から付け直す。
  osascript を実行するのは daemon である。許可は daemon を起動したアプリの名前で扱われる(DESIGN.md §7-14)。
  `shiibar-ccd --foreground` をターミナルから起動した場合は、そのターミナルの許可を別に求められることがある
- **M4(アプリ初回起動時)**: 通知の許可ダイアログ。ad-hoc 署名は再ビルドで権限がリセットされることがある
  (dev-install.sh で安定した署名 ID を使う。DESIGN.md §4.5)
- 「通知が来ない」等の切り分けは `shiibar-cc doctor`(M2 で実装)

## M2 実機スモーク(osascript 権限が要るため人間が行う)

`scripts/dev-install.sh` でバイナリ配置後、対応ターミナル(iTerm2 / Terminal.app / Ghostty 1.4.0 以上)の素のタブで試すこと
(tmux は非スコープ。§8.1):

> **フォルダを移動したら `cargo clean` を1回**。`env!("CARGO_MANIFEST_DIR")` がビルド時に
> 絶対パスを焼き込むため、リポジトリを移動するとテスト(fixtures 読み込み)が旧パスを見て
> 失敗する。クリーンビルドで直る(2026-07-04 の shiibar → shiibar-cc 移動で遭遇)。

```sh
SHIIBAR_CC_LOG=debug shiibar-ccd --foreground      # 1 タブで起動しておく
shiibar-cc doctor                            # 全項目 [ok]。初回 osascript でオートメーション許可を求められたら許可
shiibar-cc list                              # このセッションが idle で見えるか
shiibar-cc subscribe                         # 別タブで実行し、このタブで Claude のターンを回すと、状態の変化がテキストの行で出力されるか(Ctrl-C で終了)
shiibar-cc subscribe --json                  # 同じく、状態の変化が JSON の行で出力されるか(Ctrl-C で終了)
shiibar-cc focus <list で見えた target>      # 別タブから該当タブが前面に来るか
shiibar-cc focused                           # 前面タブの target が出るか
shiibar-cc focus w9t9p9:garbage ; echo $?    # 該当なしで exit 2
```

- **既知の注意**: osascript 呼び出しにタイムアウトがない。初回 TCC ダイアログ待ちやターミナルの応答遅延で
  focus/focused が一時的にハングし得る(検証中に約 2 分の事例が 1 回、再現性なし)。ハングしたら Ctrl-C でよい
- **AppleScript の制約(2026-07-04 実機で確認)**: iTerm2 の `id of session`(UUID)・`index of window` は
  取れるが `index of tab` は取れない(`-1728`)。focused は UUID のみ返す実装にしてある。
  この種の「実 iTerm2 と AppleScript の相性」は fake runner の単体テストでは捕まらないので、
  ターミナルモジュール(iterm2 / apple_terminal / ghostty)を変えたら、そのターミナルの実機で、必ず focus / focused を叩くこと

## ドッグフーディング運用

- 日常のドッグフーディングはインストール済みの `.app` で行う(`scripts/dev-install.sh` で
  `~/Applications/Shiibar CC(Dev).app` を配置。Login Item として登録され、daemon の起動・アタッチ・
  停止はアプリが管理する。DESIGN.md §4.5 / §8.8。launchd には入れない、§8.8)
- コード変更の反映は `scripts/dev-reload.sh`(下記「リリース・インストール」参照)
- daemon 単体をログを見ながら動かしたいとき(daemon とアプリの連携をいじるときなど)は
  手動運用に切り替える(daemon のコード変更を反映するだけなら、手動運用にせず `scripts/dev-reload.sh` を使う。アプリと daemon を止めてから入れ替え、アプリを起動し直す):
  アプリを Quit してからターミナルの 1 タブで
  `SHIIBAR_CC_LOG=debug shiibar-ccd --foreground` を動かし、アプリは
  `swift run --package-path app ShiibarCcApp` で起動する。アプリは起動時に既存 daemon に
  アタッチするので、手動 daemon と併用しても壊れない(バンドルにしないで実行したアプリは、daemon のバージョンを比較せずに
  アタッチする。インストール済みの `.app` は、バージョンが異なる daemon を、同梱の daemon に入れ替える — DESIGN.md §4.5「daemon のライフサイクル管理」)。
  ただしアプリを Quit すると daemon も止まる(§8.8)。インストール済みの `.app` を実行したまま、その daemon を止めて手動の daemon に切り替えない
  (実行中のアプリは、daemon が停止すると同梱の daemon を spawn するので、手動の daemon と競合する — DESIGN.md §4.5「daemon のライフサイクル管理」)
- 状態ファイルは `~/.local/state/shiibar-cc/`。壊れたら丸ごと消してよい
- Conversations の会話索引(DESIGN.md §4.6)は状態ディレクトリ内の `conversations-index.db`。
  派生データなので、表示がおかしいときは消してよい — 次の `shiibar-cc conversations index`
  (ポップオーバーまたはウィンドウを開くだけでも走る)で全再構築される(手動の再インデックス UI は無い。§8.34)
- **アプリ側の診断ログ**(daemon の `SHIIBAR_CC_LOG` とは別系統): Conversations の配信・描画は
  unified log に**異常系だけ**を既定レベルで出す(正常系の毎回のログや会話内容は記録しない —
  DESIGN.md §4.6)。会話ペインが白い・表示が来ない等の調査は:

  ```sh
  log show --last 1h --predicate 'subsystem == "cc.shiibar.menubar" AND category == "webpane"'
  ```

  category は `webpane`(会話ペインの配信異常)/ `daemon-request`(daemon への要求の失敗)ほか
  ソース内の `Logger(subsystem:category:)` を参照
- **選択中の行・ピン・主ボタンが、フォーカスがあるのに灰色のままになるときの調査**: Settings > Troubleshooting >
  Key status log を ON にして(DESIGN.md §4.5「Settings ウィンドウ」)、症状を再現させてから:

  ```sh
  log show --last 30m --style compact --predicate 'subsystem == "cc.shiibar.menubar" AND category == "keystate"'
  # 再現しながら見る場合
  log stream --style compact --predicate 'subsystem == "cc.shiibar.menubar" AND category == "keystate"'
  ```

  `check [...]` の行が、表示中の画面のウィンドウが実際に key かどうか(`windowKey`)と、色が従う状態(`isSurfaceKey`)の比較で、
  一致しない場合は行が `MISMATCH` で始まる。灰色のまま操作できている時点の行で、原因を次のように切り分ける:
  - `MISMATCH` で `windowKey=true isSurfaceKey=false`: ウィンドウは key なのに、状態が更新されていない。それより前の行で:
    - `popover observer didBecomeKey` の行が無い: key になった通知を受け取っていない
      (`window didBecomeKey` の行のウィンドウと、`popover key observers installed on` の行のウィンドウのアドレスが異なれば、別のウィンドウを監視している)
    - `model surfaceKeyChanged(...) ignored` の行: 表示中の画面(`visibleSurface`)が違うため、状態の変更を無視した
    - `popoverDidClose: popoverShown=true` の行: 閉じた報告が、次の表示の後に届いた(監視の解除(`popover key observers removed [popoverDidClose]`)と
      非表示の扱いが、表示中のポップオーバーに適用される)
  - `ok` で `windowKey=false`: ウィンドウが実際に key になっていない。`appActive=false` なら、アプリのアクティブ化が完了していない
    (`app didBecomeActive` の行が来ない)
- **README のスクリーンショット**(`docs/assets/`)は、`scripts/dev-demo.sh` が用意する撮影用の環境で撮影する。
  撮影用の環境は、サンプルの会話だけを表示し、実際の会話、セッション、アプリの設定を使用しない(`python3` が必要)
  - `start`: 一時フォルダ(`/tmp/shiibar-cc-demo.XXXXXX`。場所は `~/Library/Caches/cc.shiibar.menubar.demo.current` に記録する)に、
    サンプルの会話 10 件を持つ撮影用の HOME(`.claude/projects`)、空の状態ディレクトリ、失敗を返すだけの `claude` を作成する。
    `scripts/dev-install.sh` で配置したアプリ(`~/Applications/Shiibar CC(Dev).app`)を `~/Library/Caches/cc.shiibar.menubar.demo/Shiibar CC Demo.app` にコピーし、コピーの bundle identifier を
    `cc.shiibar.menubar.demo` に、表示名(`CFBundleName` と `CFBundleDisplayName`)をリリースと同じ `Shiibar CC` に変更して、署名し直す。`cc.shiibar.menubar.demo` の設定に、ログイン項目の自動登録を実行済みとする値を
    書き込む。インストール済みのアプリと daemon を停止し、コピーを LaunchServices に登録して、
    `open -n --env` で、`HOME`、`SHIIBAR_CC_STATE_DIR`、`PATH`(失敗を返す `claude` が先頭)を一時フォルダに設定して起動する。
    daemon が起動したら、撮影用の daemon に、サンプルの会話 2 件のスターを付ける(`shiibar-cc conversations star`)
  - **コピーを使用する理由**: アプリの設定(表示の設定、ウィンドウの配置、ログイン項目の登録の状態)は、bundle identifier ごとの保存先にある。
    コピーは撮影用の保存先を使用するので、スクリーンショットは既定の設定で表示され、インストール済みのアプリの設定は変更されない。スターと Archive は daemon の状態ディレクトリにあり、撮影用の環境は別の状態ディレクトリを使用する。
    スクリプトは、撮影用の HOME では、identifier が撮影用の値でないアプリを起動しない
  - **コピーを `~/Library/Caches` に配置する理由**: 通知の仕組みは、バンドルが `/tmp` にあるアプリを受け付けない
    (通知の許可の確認も、通知も表示されない。2026-11-22 に、macOS 27.2 で確認)。初回の起動で、通知の許可の確認が表示される
  - `start` が途中で失敗した場合は、`cleanup` を実行する(インストール済みのアプリを停止した後の失敗でも、`cleanup` がアプリを起動し直す)
  - `stage`: Running に、working、idle(確認済み)、waiting(未確認。約 3 秒後に通知が表示される)の 3 行を登録する。
    セッションごとに、端末を持つ別のプロセスから `shiibar-cc-hook` を実行する(同じ pid からの、`session_id` が異なる report は、
    入れ子のセッションとして無視されるため — DESIGN.md §3.6)。行の `session_id` は、サンプルの会話と一致する。何度でも実行できる
  - **行は `cleanup` まで残る**: `claude` が失敗を返すので、daemon の reconcile はどの回も gather の失敗になり、エントリを変更しない
    (アプリは、この場合に警告を表示しない。daemon は、`stage` から 24 時間が経過した行を削除する)。経過時間は増え続けるので、戻す場合は `stage` を実行し直す
  - `banner`: 完了するセッションを 1 つ加えて、完了の通知を表示する(本文は 1 文である)
  - `cleanup`: 撮影用のアプリ、daemon、hook の報告に使用したプロセスを停止し、アプリのコピー(LaunchServices の登録を含む)、
    一時フォルダ、`cc.shiibar.menubar.demo` の設定とオートメーションの許可(`tccutil reset AppleEvents`)を削除して、インストール済みのアプリを起動する。撮影用の環境が無い状態で実行しても、問題は無い
    (一時フォルダが無い場合も、残っているコピーと設定を削除する)
  - `cleanup` の後に残るもの: 撮影用のアプリが通知の許可を求めた場合の、System Settings の通知の項目(`Shiibar CC` と表示される)
  - 撮影用のアプリのログの subsystem は `cc.shiibar.menubar.demo` である
  - `SHIIBAR_CC_DEMO_NO_APP=1` を指定すると、アプリのコピーの作成と、アプリの停止と起動を除く処理だけを実行する(データだけを確認する場合に使用する)。
    daemon は `PATH=<一時フォルダ>/bin:$PATH SHIIBAR_CC_STATE_DIR=<一時フォルダ>/state shiibar-ccd --foreground` で手動で起動する
    (daemon は起動時と定期に reconcile を実行するので、失敗を返す `claude` を `PATH` の先頭に配置する。`start` が表示する)。この指定では `start` はスターを付けないので、daemon の起動後に `shiibar-cc conversations star` で、表示された順に付ける(`start` がコマンドを表示する)。hook の報告に使用する `shiibar-cc-hook` は `SHIIBAR_CC_DEMO_HOOK` で、`conversations star`、`seen`、`remove` に使用する `shiibar-cc` は `SHIIBAR_CC_DEMO_CLI` で指定できる
  - **撮影の手順**: 画面全体を `screencapture -x` で撮影し、`sips -c <高さ> <幅> --cropOffset <y> <x>` で切り抜く(どちらも macOS に含まれる)。
    アプリの操作は `scripts/screenshot/` のスクリプトで行う(`swift scripts/screenshot/<名前>.swift` で実行する。使い方は各ファイルの先頭のコメント)。
    - `windows.swift`: 画面上のウィンドウの位置と大きさ(ポイント)を一覧する。切り抜く範囲を決めるのに使用する
    - `click.swift` / `scroll.swift`: 指定した位置をクリック / スクロールする。クリックの回数に 0 を指定すると、ポインタの移動だけを行う
    - `fillbar.swift`: 切り抜いた画像の、メニューバーの帯にある、ほかのアプリのアイコンを、同じ行の左右の色で塗りつぶす
    - 前提: ターミナルのアプリに、画面収録(無いと空の画像になる)、アクセシビリティ(クリック、スクロール、System Events による画面の操作)、System Events のオートメーションの許可が必要である。
      画面のロック中は撮影できない。システムのアクセントカラーは既定の青、メニューバーの時計は時刻だけの表示で撮影する
    - 選択中の行は、画面が key でない間は灰色で表示される(DESIGN.md §4.5「行の選択」)。スクリプトのクリックと `screencapture` は
      ターミナルを前面にしないが、ターミナルへの入力はターミナルを前面にして、ポップオーバーを閉じる。そのため、1 枚の撮影に必要な操作
      (ターミナルを隠す、クリック、待ち時間、撮影)は、1 行のコマンドにつないで実行し、実行の後はターミナルを操作しない
    - 撮影の前に、撮影用のアプリのアイコンを、メニューバーの右端(コントロールセンターの左)に ⌘ を押しながらドラッグする
      (位置は撮影用のアプリの設定に保存され、`cleanup` で削除される)。ターミナルは System Events で `visible` を `false` にして隠す。
      ステータス項目の位置は、System Events の `menu bar items of menu bar 2`(撮影用のアプリのプロセス)で取得する
    - 順序: `stage` の後、その waiting の通知が消えてから、`banner` を実行し、約 3 秒後に完了の通知を撮影する。続けて、ポップオーバー、ウィンドウの順に撮影する。
      ポップオーバーの高さは `defaults write cc.shiibar.menubar.demo cc.shiibar.popoverHeight -float <ポイント>` で指定し、ポップオーバーを開き直す。
      ウィンドウの大きさと位置は、System Events で 1 つずつ設定する(同時に設定するとエラーになる)
    - 座標: スクリプトの位置の引数と `windows.swift` の出力はポイント、`sips` と `fillbar.swift` の引数は画像のピクセル(Retina のディスプレイでは 2 倍)である
    - working の状態記号は形が変化するので、間隔を空けて数枚撮影し、形が分かる画像を選ぶ
  - 見た目を変更したリリースの後は、撮影し直す

## アイコンまわりの開発メモ

利用者には関係ないが、アイコンを触るときに必要になる知識。

- **トレイアイコン**: 描画は `app/Sources/ShiibarCcApp/TrayIconRenderer.swift`(数値は `TrayIconMetrics` に集約)。
  見た目の正は `docs/menubar-design.html`。数値を変えたら menubar-design.html のモック SVG も同じ値に更新する
- **トレイアイコンの更新経路を変更したときの CPU の確認**: 画像を設定する前の判定(DESIGN.md §4.5)を
  経由せずに画像を設定すると、操作をしない状態でも CPU を使用し続ける。判定の単体テストは
  `TrayImageGateTests` である。実機では、ポップオーバーとウィンドウを閉じた状態で
  (working のセッションの有無は問わない)、`ps -o pcpu= -p "$(pgrep -x ShiibarCcApp)"` を
  数秒の間隔で数回実行し、どの回も 1% 未満であることを確認する。メニューバーの明暗が異なる複数の
  ディスプレイを接続している場合は、その構成でも確認する。1% 以上の場合は、`sample ShiibarCcApp 3` の
  出力に `-[NSStatusItem _updateReplicants]` が継続して現れるかどうかを確認する
- **アプリアイコン**: `scripts/generate-app-icon.swift` が唯一の原本。dev-install.sh がこれを実行して
  `.icns` を生成・同梱するので、リポジトリに `.icns` はコミットしない。
  例外は README 用の `docs/assets/app-icon.png`(コミット済みの生成物)— デザインを変えたら
  `swift scripts/generate-app-icon.swift <出力先>` で作り直して差し替えること
- **アイコンが反映されないとき**(キャッシュの層が複数ある):
  1. Info.plist の `CFBundleVersion` は install ごとにタイムスタンプが入る(LaunchServices /
     iconservices のキャッシュが bundle ID + バージョンをキーにするため。固定値だと古い登録が勝ち続ける)
  2. Finder のアイコン: `touch <app>` + `killall Finder`
  3. LaunchServices の登録: `lsregister -f <app>`(パスは
     `/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister`)
  4. **通知バナーだけ汎用アイコンになる場合**: 通知システムは `~/Library/Preferences/com.apple.ncprefs.plist`
     内のアプリ記録に**バンドルパス**を保持しており、.app をリネームするとこのパスが旧名を指したまま残る
     (許可の照合は署名要件なので通知は届き続け、アイコンだけ壊れる。再起動でも直らない。実測 2026-07-05)。
     対処: `defaults export com.apple.ncprefs` → 旧パスを新パスに置換 → `defaults import` →
     `killall usernoted` → アプリ再起動。plist を直接編集しない(cfprefsd のキャッシュに負ける)。
     なお .app のリネーム(= パスが変わる)でも、**旧パスのバンドルを先に削除してから**同一署名・
     同一 bundle id の新バンドルを**新パスで**起動した場合は、通知システムが ncprefs のパスを
     自動で新パスに追従させることがあり、この手当てが不要なことも(実測 2026-07-05)。
     書き換え前に `defaults export com.apple.ncprefs - | grep -o 'shiibar[^<]*'` で現状を確認するとよい
  5. **新規インストール直後に汎用アイコンのままになることがある**: dev-install.sh が組み立て・署名の
     あと、起動前に `lsregister -f <app>`(上記 3)を自動で実行する。それでも直らない場合の
     手動フォールバックは `killall Dock`(Dock プロセスもアイコンキャッシュを持つ。実測 2026-07-07)
  6. **リリース(brew)版はキャッシュバスターが無い**: dev 版と違い CFBundleVersion がバージョン固定
     (スモークした物 = 公開する物 — 下記「リリース手順」参照)なので、アイコンを変えたリリースを同じマシンに入れると
     旧アイコンのキャッシュが残ることがある。lsregister / `killall usernoted` / `killall Dock` で
     落ちない場合、`brew uninstall` → `brew install` の入れ直し(登録の削除 → 再作成)で解決した
     (通知バナーのアイコンで実測 2026-07-09)。新規マシンには旧キャッシュが無いので利用者影響はない

## リリース・インストール

- `scripts/dev-install.sh`: リリースビルドして `~/Applications/Shiibar CC(Dev).app`
  (`SHIIBAR_CC_APP_DIR` で上書き可)を組み立て、安定したローカル署名 ID で署名する
  (再ビルドで通知権限がリセットされないようにするため。DESIGN.md §4.5。ID が無ければ
  `scripts/lib/make-local-signing-identity.sh` で作成する)。
  アプリの名前(`CFBundleName` と `CFBundleDisplayName`)も `Shiibar CC(Dev)` にする。brew の cask のアプリ(`/Applications/Shiibar CC.app`)と、
  Finder、Dock、アプリの切り替え、オートメーションの許可のダイアログで区別するためである。名前は `scripts/lib/bundle.sh` の
  `DEV_DISPLAY_NAME` と `DEV_APP_NAME` に置き、開発用のスクリプトはそれを使う。bundle identifier(`cc.shiibar.menubar`)と実行ファイルの名前は
  リリースと同じなので、通知の許可、設定、Login Item はリリースと共通である。
  ファイル名が `Shiibar CC.app` の開発用のインストール(`~/Applications/Shiibar CC.app`)が残っていれば、止めて削除する(`SHIIBAR_CC_APP_DIR` が
  `/Applications` の場合は、その名前は cask のアプリなので、対象にしない)。`~/.local/bin/`
  (`SHIIBAR_CC_BIN_DIR` で上書き可)には bundle 内バイナリ(`shiibar-cc` / `shiibar-ccd` / `shiibar-cc-hook`)へのシンボリックリンクを配置する。
  最後にアプリを 1 回起動する(Login Item として自己登録。§4.5)。hooks は Claude Code
  プラグインとして配布するため(§4.1/§8.19)、`~/.claude/settings.json` はこのスクリプトが
  一切触らない。プラグインの導入と更新は、同梱した `shiibar-cc` の `setup --marketplace <リポジトリのパス>` を実行して行い、
  プラグインはリポジトリの `plugin/` から読まれる(上記「hooks の検証」。`enabledPlugins` の値と登録済みの取得先による分岐は DESIGN.md §4.4)。
  `setup` が失敗しても、インストールは続行し、警告と再実行のコマンドを表示する。手でプラグインを導入または更新する場合も、`shiibar-cc setup` を実行する
  (引数なしでは、取得先が GitHub になる)
- `scripts/dev-uninstall.sh`: 一段のみ(引数を取らない。DESIGN.md §8.20)。`.app`
  (Login Item 登録ごと。`Shiibar CC(Dev).app` と、ファイル名が `Shiibar CC.app` の開発用のインストールの両方。
  `/Applications` の cask のアプリは削除しない)・`~/.local/bin/` のシンボリックリンク・state dir
  (`SHIIBAR_CC_STATE_DIR` の既定パス)・`defaults delete cc.shiibar.menubar`・
  ローカル署名 ID(`shiibar-cc-local-signing`、`scripts/lib/signing.sh`)の
  `security delete-certificate`・`tccutil reset AppleEvents cc.shiibar.menubar` を
  常に実行する。hooks の撤去はプラグイン管轄なので `~/.claude/settings.json` は触らず、
  `claude plugin uninstall shiibar-cc` を案内するだけ。通知許可だけはプログラムから削除できない
  ため、システム設定 → 通知 からの手動削除を案内して終わる
- `scripts/dev-reload.sh`: 日常のホットスワップ。デバッグビルド(cargo + swift)を作り、
  インストール済みアプリ(`Shiibar CC(Dev).app`)を Quit し、daemon が確実に終了するのをスクリプト側で保証してから
  (Quit 経由の shutdown 送信は投げっぱなしでプロセス終了と競合して失われ得るため、
  socket への `{"cmd":"shutdown"}` → SIGTERM → SIGKILL の順に確認する)、bundle 内の
  バイナリを差し替え、dev-install.sh と同じ安定した署名 ID で再署名して(`scripts/lib/signing.sh`。
  ID が keychain に無ければ警告付きで ad-hoc にフォールバック)、アプリを再起動する。
  署名 ID が安定しているので、通知権限はリロードをまたいで維持される(§4.5)。
  アプリ未インストールの環境ではビルドのみ行い、手動運用の手順
  (`shiibar-ccd --foreground` + `swift run`)を表示する
- 動作確認は `shiibar-cc doctor`(daemon 疎通・hooks 設定・PATH(`shiibar-cc-hook` と `shiibar-cc`)・osascript 権限を順に表示)

### 正式配布(brew cask)

正式導入経路は `brew install --cask bufferings/tap/shiibar-cc`(arm64 のみ)。cask 定義の正はこの
リポジトリの `packaging/homebrew/shiibar-cc.rb`(`{{VERSION}}` / `{{SHA256}}` プレースホルダ入りの
テンプレート)。tap リポジトリ `bufferings/homebrew-tap` の `Casks/shiibar-cc.rb` へは、リリース publish
時に `.github/workflows/bump-cask.yml` が生成コミットを push する — 手で編集しない。

### リリース手順

タグの前にパイプライン一式をリハーサルしたいとき(初回・secrets を変えたあと)は **dry-run** が使える:
Actions タブ → Release → Run workflow(workflow_dispatch)。実 secrets で署名・公証・staple まで走り、
Release は作らず zip を workflow artifact に置く。

main への変更は、どの手順でも、プルリクエストのマージで反映する(上記「リポジトリ設定と Secrets の運用」)。
タグは、マージ後の main のコミットに付ける。タグを付ける前に、そのコミットの CI(main への push で実行される)の成功を確認する。

1. リリースコミットで `plugin/.claude-plugin/plugin.json` の `version` をタグと同じ番号に上げる
   (**hooks を変えていなくても**。bump = hooks 配布のゲート — Claude Code は version が変わらない限り
   キャッシュした plugin を使い続ける。DESIGN.md §4.1)。`Cargo.toml` とはタイミングが違う点に注意:
   あちらは前リリースの publish 直後に bump 済み(手順 7)、こちらはリリースコミットで初めて上げる
2. タグ `vX.Y.Z` を push する(タグは **`Cargo.toml` の `[workspace.package]` の version・
   `plugin.json` の version と三点一致必須**。`.github/workflows/release.yml` の `check-version.sh` が
   検査し、不一致ならビルド前に失敗する)
3. Actions が arm64 ビルド → Developer ID 署名(hardened runtime)→ 公証 → staple → zip を行い、
   **draft** の GitHub Release を作る。ノート本文は自動生成(コミット件名の列挙)なので、
   **draft の冒頭に利用者向けの概要を足す**: リード 1 文 + 利用者視点の節(機能 / Fixed / Changed)、
   自動生成の一覧は `## Commits` 見出しの下にそのまま残す。文言は所有者確認を経てから publish へ。
   本文の差し替えは `scripts/release/draft.sh notes vX.Y.Z <notes-file>` で行う。
   **draft を API で直接 PATCH しない**: `tag_name` を含めずに本文だけを PATCH すると、draft の
   `tag_name` が `untagged-…` になることがある(v0.5.2 で、PATCH 直前の読み取りでは `v0.5.2`、
   本文だけの PATCH の応答では `untagged-…` だったことを確認。同じ手順を踏んだ v0.5.0 も同じ原因と
   推定している)。
   `draft.sh` は毎回の PATCH に `tag_name` を含め、操作の前後に `tag_name` を読み直して、
   食い違えば止まる。draft は release ID で特定する(タグ名経由の `gh release edit <tag>` は
   draft に対して不安定で、`tag_name` を失った draft はタグ名では見つからない)
4. 所有者が draft の zip を実機スモークする
5. スモーク OK なら `scripts/release/draft.sh publish vX.Y.Z` で draft を publish する(この操作が
   正式な公開)。`draft.sh` は publish の前後に `tag_name` を確認し、最後に
   `https://github.com/bufferings/shiibar-cc/releases/download/vX.Y.Z/shiibar-cc-X.Y.Z-arm64.zip`
   が 302/200 を返すことを確認する。この確認では URL にクエリ文字列を付ける: 素の URL は、404 を
   返していた間の応答が 1 分ほど返り続けることがある(v0.5.2 で、復旧後も素の URL は 404 のまま、
   クエリ付きの URL は 302 を返したことを確認)。`brew` も素の URL を取得するので、その間は同じ
   404 を受けうる。
   それでも `tag_name` が `untagged-…` のまま release が公開された場合の復旧は、`tag_name` を
   PATCH した上で **draft に戻して再 publish** する(asset と release ID は保持される):
   `gh api -X PATCH repos/bufferings/shiibar-cc/releases/<id> -f tag_name=vX.Y.Z -F draft=true`
   のあと `scripts/release/draft.sh publish vX.Y.Z` を再実行する(`<id>` は `draft.sh` の
   エラー出力に出る)。bump-cask の rerun は
   壊れた元イベントを再生するだけなので直らない — 正しい `tag_name` は新しい
   `release: published` イベントでしか届かない。復旧後に `git ls-remote --tags origin` を確認する —
   壊れた publish は `untagged-…` という名前の**実タグ**をリポジトリに作ることがあり、
   残骸なら削除する(`git push origin --delete untagged-…`。v0.5.0 の実例では v0.5.0 と
   同一コミットを指す重複だった)
6. `release: published` をトリガーに `bump-cask.yml` が起動し、公開済みの zip から sha256 を
   再計算して tap の cask を更新する(完走後、tap の `version` / `sha256` を確認する)。
   `tag_name` が `vX.Y.Z` の形でないイベントでは、`bump-cask.yml` は tap を更新せずに失敗する
   (`untagged-…` のまま公開されたイベントで、tap の cask を `version "untagged-…"` に
   書き換えないためのガード)。失敗していたら、手順 5 の復旧で再 publish する
7. **publish 直後に** `Cargo.toml` の `[workspace.package]` の version を次の番号(まず patch)へ
   bump するプルリクエストを作成して、マージする(`plugin.json` は上げない — 次のリリースコミットまで公開済みの番号を保つ)

**公開後のタグは再利用禁止**。公開前に失敗した draft は削除してよいが、タグは削除できない
(ルールセット `protect-release-tags` が `v*` タグの削除と付け替えを禁止している)。タグを付け替える必要が
生じたら、そのバージョンは飛ばして次の patch としてリリースする(v0.5.1 の実例: 公証の失敗と cargo-deny の
失敗のあと、修正を v0.5.2 としてリリースした。`v0.5.1` のタグはリリースのないまま残っている)。

### バージョンの原則

- リポジトリの `Cargo.toml` の version は常に「次に出す番号」を指す
- dev ビルド(`scripts/dev-install.sh`)はそれに `-dev` サフィックスを付けて名乗る
  (About パネルで見分けられる。DESIGN.md §4.5)
- 機能が入るリリースは 0.x を上げる。修正だけのリリースは 0.x.y を上げる
- publish 後はまず patch へ bump しておけばよい。次のリリースの内容が固まった時点で、
  実態(minor か patch か)に合わせて上げ直してよい

### リリースで使う secrets

- `.github/workflows/release.yml`: `DEVELOPER_ID_CERT_P12` / `DEVELOPER_ID_CERT_PASSWORD`
  (Developer ID Application 証明書)/ `APPLE_API_KEY_P8` / `APPLE_API_KEY_ID` / `APPLE_API_ISSUER_ID`
  (公証用の App Store Connect API キー)
- `.github/workflows/bump-cask.yml`: `TAP_PUSH_TOKEN`(tap リポジトリ `bufferings/homebrew-tap` への
  push 権限)

値の作り方はここには書かない(名前と用途のみ)。

### dev 版と brew 版の切り替え

同居させず、常にどちらか一方にする:

- リリース検証・brew への移行: `./scripts/dev-uninstall.sh` → `brew install --cask bufferings/tap/shiibar-cc`
- 開発に戻る: `brew uninstall --cask shiibar-cc` → `./scripts/dev-install.sh`

署名方式が切り替わる(ローカル自己署名 ↔ Developer ID)ため、切り替えるたびに通知許可と、対応ターミナルの
Automation 許可の再確認ダイアログが 1 回ずつ出るのは想定内(切り替えはリリース検証時だけなので頻度は低い)。
