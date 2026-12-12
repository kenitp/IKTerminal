# IkTerminal アーキテクチャ設計

## 1. 技術選定

| 用途 | 採用 | 理由 |
| --- | --- | --- |
| GUI | eframe / egui 0.35 (Glow) | 即時モードで状態管理が単純。wgpu より大幅に省メモリ |
| 端末エミュレーション | alacritty_terminal 0.26 | 実績ある VT パーサとグリッド。ConPTY 制御 (`tty`) も同梱 |
| SSH | russh 0.63 (`ring`) | Pure Rust。aws-lc は NASM が必要なため使わない |
| SFTP | russh-sftp 3 | russh のチャネル上で動作 |
| 非同期 | tokio (2 ワーカー) | SSH / SFTP の I/O 専用 |
| シリアル | serialport 4 (`default-features = false`) | COM ポートの列挙と読み書き。libudev は使わない |
| ダイアログ | rfd | OS 標準のファイル選択 |
| クリップボード | arboard | 右クリック貼り付け (egui のイベントを介さない読み取り)。Linux は X11 と Wayland |
| インストーラ | Inno Setup 6 | Windows の単一 exe 配布。Linux は tar.gz |
| 更新の HTTP | Windows は WinHTTP。Linux は ureq 2.9 (`rustls` + `ring`) | 暗号は ring に揃える。aws-lc は使わない |
| タスクトレイ | tray-icon 0.26 (`default-features = false`)。Linux は `ksni` | Win32 と D-Bus。GTK は使わない |

## 2. レイヤー構成

```
app (オーケストレーション: タブ、ダイアログ、ショートカット)
 |-- ui        プレゼンテーション層 (egui 描画と入力)
 |-- session   アプリケーション層 (1 タブ = 端末 + バックエンド)
 |-- backend   I/O 層 (local / ssh / sftp / serial / lan / netif)
 |-- terminal  コア層 (端末状態と UI 非依存の共有状態)
 |-- sshconfig 独立モジュール (OpenSSH config の解決と編集)
 |-- settings  独立モジュール (設定の永続化)
 |-- cursor    独立モジュール (SSH 上の cursor をローカル Cursor で開く)
 |-- tray      独立モジュール (タスクトレイ常駐)
 `-- update    独立モジュール (最新 Release の確認と適用)
```

依存は上から下への一方向とする。

- `terminal` は egui の `Context` (再描画要求) 以外の UI 要素に依存しない。
- `backend` は `ui` を参照しない。ユーザーへの問い合わせ (パスワード、ホスト鍵確認) は `terminal::Shared::ask` でキューに積み、`ui::prompt_dialog` が取り出して応答する。
- `sshconfig` と `settings` は他モジュールに依存しない。
- `update` は `app` から使う。`ui` には依存しない。
- `cursor` は `sshconfig` と `terminal::RemoteDir` だけを使う。起動は `app` が行う。
- `tray` は `app` から使う。`ui` と `backend` には依存しない。

## 3. モジュール

| パス | 役割 |
| --- | --- |
| `main.rs` | ウィンドウ設定と起動。OS のタイトルバーは出さない |
| `launch.rs` | 起動引数の解決 (`ikt [フォルダ]` / `-e`) |
| `instance.rs` | 単一インスタンス。後続の起動は既存プロセスへフォルダを渡して終了する |
| `update.rs` | 最新 Release の確認と、`Ver.Up` で始める更新。`app` だけが使う |
| `frame.rs` | OS タイトルバーを消す。Windows ではこのスレッドの winit ウィンドウから `WS_CAPTION` を外す |
| `app.rs` | 全体状態、タブと複数ウィンドウ、バナー、ドロップ処理、ショートカット |
| `settings.rs` | `Settings` の読み書き (`key=value`) |
| `cursor.rs` | `cursor` 行の解釈、リモートパスの解決、Cursor の起動 |
| `tray.rs` | タスクトレイのアイコンと「表示」「終了」 |
| `session.rs` | `Session`: `Term` と `Shared` の生成、ローカル / SSH / シリアルの起動、リサイズ、終了処理 |
| `terminal/shared.rs` | `Shared` (タイトル、状態、サイズ、`PtyIo`、問い合わせキュー、SSH の作業ディレクトリ)、`Listener` (端末イベント) |
| `terminal/osc.rs` | OSC 7 / 9;9 / 1337 から作業ディレクトリとホームを取り出す |
| `terminal/palette.rs` | 配色 (Tokyo Night) と色解決 |
| `backend/mod.rs` | 共有 tokio ランタイム |
| `backend/local.rs` | シェル検出、PTY 起動 (Windows は ConPTY、Linux は POSIX PTY。alacritty の `tty` + `EventLoop`) |
| `backend/cwd.rs` | ローカルシェルの作業ディレクトリ (Windows はプロセスの PEB、Linux は `/proc/<pid>/cwd`) |
| `backend/serial.rs` | COM ポートの列挙と、8N1 でのバイト転送 |
| `backend/bitwarden.rs` | SSH 前に Bitwarden デスクトップが止まっていれば起動する |
| `backend/netif.rs` | NIC の IPv4 アドレスとプレフィックス長 (Windows は `GetIpAddrTable` と `ConvertInterfaceLuidToAlias`、Linux は `getifaddrs`)。停止中とループバックは除く |
| `backend/lan.rs` | `Range`: プライベートの `/16` から `/30`。`Scanner`: その範囲のポート開放スキャン、任意のパスワード認証確認、名前解決 (NetBIOS ノードステータス照会、無ければ OS 逆引き。Windows は `GetNameInfoW`、Linux は `getnameinfo`) |
| `backend/ssh/mod.rs` | 接続 (ProxyJump の連鎖)、シェルチャネルの入出力ループ |
| `backend/ssh/handler.rs` | ホスト鍵検証 (known_hosts) |
| `backend/ssh/known_hosts.rs` | 変わったホスト鍵の行を除き、新しい鍵を足す |
| `backend/ssh/auth.rs` | 認証の順序制御 (渡されたパスワードを最初に試す)。ユーザーが未定ならユーザー名を尋ね、ローカルのアカウント名は使わない。受け入れられたアカウントを返す |
| `backend/ssh/probe.rs` | パスワードだけでログインできるかの確認。シェルは開かず、`known_hosts` は変えない |
| `backend/sftp.rs` | `SftpClient`: 一覧、操作、転送 (再帰・進捗・中止) |
| `sshconfig/resolve.rs` | `SshConfig`: Include / Host / Match all の解決。ホスト一覧はエイリアス名の昇順 (大文字小文字は区別しない)。表記は config のまま。IP アドレスは数値順 |
| `sshconfig/document.rs` | `Document`: 書式を保持した編集用モデル |
| `sshconfig/command.rs` | シェル行から `ssh` コマンドを取り出し、接続成功後に config へ追記する。`rename_host` で IP のエイリアスを置き換える |
| `ui/theme.rs` | 色定数と egui スタイル |
| `ui/fonts.rs` | システムフォントの mmap 読み込み、`TermFont` (セル寸法) |
| `ui/widgets.rs` | 共通ウィジェット |
| `ui/tabbar.rs`, `ui/sidebar.rs` | タブバー (ウィンドウ移動、タブの並べ替えと切り離し、新規タブメニュー、ディレクトリのホバー)、サイドバー。操作は `TabAction` / `SidebarAction` で `app` に返す |
| `ui/chrome.rs` | 枠なしウィンドウのリサイズ端 |
| `ui/ssh_save_dialog.rs` | `ssh` コマンドを config に追加するか尋ねるダイアログ |
| `ui/scan_dialog.rs` | LAN スキャンの範囲の選択。`ScanResult::Start(Range)` を返す |
| `ui/alias_dialog.rs` | IP のエイリアスを `hostname.local` などに変えるか尋ねる。`AliasResult::Rename(String)` を返す |
| `ui/ssh_login_dialog.rs` | LAN スキャンで選んだ機器のエイリアス、ユーザー、パスワード入力 |
| `ui/serial_dialog.rs` | COM ポートとボーレートの選択 |
| `ui/terminal/view.rs` | 端末ウィジェット: 入力、選択、選択中のスクロール、IME |
| `ui/terminal/link.rs` | 表示セル上の `http://` / `https://` |
| `browser.rs` | http(s) URL を OS のブラウザで開く。`app` だけが使う |
| `ui/terminal/render.rs` | グリッド描画 (背景、文字、装飾、カーソル、変換中文字列) |
| `ui/terminal/input.rs` | キー / 貼り付け / マウスのエスケープシーケンス生成 |
| `ui/sftp_panel.rs` | SFTP パネル |
| `ui/config_editor.rs` | SSH config 編集ウィンドウ |
| `ui/prompt_dialog.rs`, `ui/settings_dialog.rs` | 問い合わせダイアログ、設定ダイアログ |

UI コンポーネントは状態を直接変更せず、結果 (`*Action` / `*Result`) を返して `app` が処理する。

## 4. データフロー

### 4.1 端末出力

- ローカル: PTY (Windows は ConPTY、Linux は POSIX PTY) の出力を alacritty の `EventLoop` スレッドがパースして `Term` に反映する。完了したら `Listener` が `Wakeup` で再描画を要求する。
- SSH: tokio タスクがチャネルのデータを `vte::ansi::Processor` に渡して `Term` に反映し、再描画を要求する。同期更新モード (DEC 2026) はタイムアウトで解除する。
- シリアル: 専用スレッドが COM ポートを読み、同じパーサに渡す。ウィンドウサイズは端末グリッドだけを変える。
- 描画: UI スレッドは毎フレーム `FairMutex` をロックしてグリッドを描画する。

### 4.2 端末入力

- `ui::terminal::view` がキーを `input::encode_key` でバイト列に変換して `Session::write` に渡す。
- `app` は先にショートカットを消費する。Ctrl+W は開いているタブを閉じ、対応する `Key` と制御文字 `\x17` は端末へ渡さない。
- Ctrl+クリックが `http://` または `https://` の上なら、その URL を `app` に返す。`app` がブラウザを開く。Windows は `ShellExecuteW`、Linux は `xdg-open`。マウスレポートへはそのクリックを渡さない。
- `Session::write` は `Shared` の `PtyIo` に渡す。実体はローカルなら `EventLoopSender`、SSH なら mpsc チャネル。
- リサイズは `Term::resize` と `PtyIo::resize` を同時に行う。SSH では window-change を送る。

### 4.3 SSH 接続シーケンス

1. `SshConfig::resolve` で対象と ProxyJump の各ホストを解決する。
2. 各ホップについて次を行う。
   - TCP 接続 (2 段目以降は前段の `direct-tcpip` チャネル) を `ConnectTimeout` 以内に確立する。
   - ハンドシェイクを行う。ホスト鍵の確認はユーザー応答を待つため、タイムアウトの対象外とする。
   - 認証する。対象ホストで受け入れられたアカウントを `Shared::login_user` に入れる。
3. シェルの前に exec チャネルで `$HOME`、`$PWD`、`hostname` (無ければ `uname -n`) を 1 行ずつ読む (2 秒で打ち切り)。ディレクトリは `RemoteDir` に、ホスト名は DNS 名の文字だけのときに `Shared::login_host` に入れる。
4. PTY を要求してシェルを起動し、入出力ループに入る。
5. 確立した接続は `Link` (`OnceLock`) で公開し、SFTP が同じ接続上に別チャネルを開く。

### 4.4 LAN スキャン

1. 「スキャン」で `app` が `netif::interfaces` で NIC ごとの IPv4 とプレフィックス長を読み、`lan::local_ipv4` (UDP ソケットを既定ルートへ `connect` するだけで送信はしない) で既定ルートのアドレスを得て、`ui::scan_dialog` を開く。NIC ごとの候補は `Range::for_interface` が作る。入力は `Range::parse` で検証する。選んだ範囲は `app` が覚え、次に開いたときの既定にする。ダイアログで「SSH認証を試す」をオンにしてユーザーとパスワードを入れると、そのアカウントも一緒に渡す。
2. `Scanner::start(range, ...)` が、今回の範囲に入る前回の結果だけを消し、別の範囲の結果は残す。`range` に含まれる自分のアドレスを `netif::interfaces` から探して除き、tokio タスクで各アドレスへ TCP 接続を試す。`/24` より広い範囲は、自分を含む `/24` に近い順に並べる。同時に走らせるのは 64 台まで、試行の開始は `tokio::time::interval` で 5 ms 間隔 (毎秒 200 件) に抑え、1 台 0.3 秒で打ち切る。SYN と ARP の集中で、ルーターや VPN、侵入検知が RDP など他の通信を切らないようにするためである。自分のアドレスは除く。直近に投げたアドレスと完了数は atomic に書き、サイドバーが毎フレーム読む。今回の範囲で未登録の機器が無いときは、その旨を表示する。
3. 開いていたアドレスはすぐ mpsc で `app` に渡し、再描画を要求する。名前解決は設定 `scan_names` が有効なときだけ、別タスクの `spawn_blocking` で行い、3 秒以内に分かった名前だけを後から送る。まず見つかった機器だけへ NetBIOS ノードステータス照会 (UDP 137 へ 50 バイトを 1 回、0.8 秒待つ) を送り、一意のワークステーション名 (接尾 0x00) を使う。プライベート網には逆引きゾーンが無いことが多いため、これを先に試す。返らなければ OS の逆引きにかける。OS の逆引きは NetBIOS などで長く待つことがあるため、スキャンの完了は名前解決を待たない。受信側はスキャン完了後も、最後の逆引きが終わるまでチャネルを読む。アカウントが指定されているときは、開いていたアドレスへ `ssh::probe_password` を最大 32 並列で行う。パスワード認証のみで、8 秒で打ち切る。未登録のホスト鍵はその試行限り受け入れ、`known_hosts` は変えない。鍵が変わっていたら失敗とする。確認後は切断する。結果は `AuthCheck` として機器に載せる。
4. `app` は毎フレーム結果を取り込み、config に登録済みのものを除いてサイドバーに渡す。
5. 機器を選ぶと `ui::ssh_login_dialog` が `HostDraft` とパスワードを返す。認証を試した機器では、そのユーザーとパスワードをダイアログに入れる。`app` は `user@host:port` の SSH セッションを開き、`PendingSave` として覚える。セッションが `Running` になったら `sshconfig::save_host` で書き込み、終了したら破棄する。

### 4.5 SFTP

- 操作はすべて tokio タスクで実行し、結果を `Arc<Mutex<Listing>>` と `Transfer` (atomic で進捗を持つ) に書く。UI は毎フレームそれを読む。
- パネルを開くとき、`RemoteDir` の作業ディレクトリを `open_dir` する。未取得なら `.`。開いたあとの移動先は、パネルを閉じるまで保つ。
- 転送は 256KB 単位でコピーし、チャンクごとに中止フラグを確認する。

## 5. 主要な設計判断

- **省メモリ**
  - レンダラは Glow を使う。eframe の最小アプリでも wgpu は Glow の約 2.5 倍のプライベートメモリを消費する。
  - Glow 自体のベースライン (GPU ドライバ分) は残るが、アプリ自身による増分は数 MB に抑える。
  - フォントは `memmap2` でマップして `'static` として egui に渡し、複製しない。
  - CJK フォールバックには TTC を使う。
  - スクロールバックは alacritty のリングバッファを使う。
- **描画の効率化**: ASCII が連続するセルは 1 回のテキスト描画にまとめる。背景は予約したシェイプスロットに入れて文字の下に描く。
- **UI フォント**: 欧文と和文のベースラインのずれを避けるため、Windows では和文 UI フォント (Yu Gothic UI、なければ Meiryo UI) を主に使う。Linux では Noto Sans CJK などが見つかればそれを使い、無ければ Noto Sans / DejaVu Sans に落とす。
- **config 編集の往復保持**: `Document` は行単位でオプションと生テキスト (コメント・空行) を保持する。変更した項目以外はそのまま書き戻す。
- **Match**: `Match all` 以外の条件は評価できないため、一致しないものとして扱う。誤って設定が適用されるのを防ぐ。
- **ホスト鍵**: 未登録の鍵はユーザーが承認した場合のみ登録する。変更された鍵は警告し、ユーザーが選んだときだけ同じ方式の古い行を削除して新しい鍵を登録し、接続する。断れば拒否する。行番号は russh と同じく、コメント行を数えない。
- **枠なしウィンドウ**: タブバーの空きをドラッグ領域にし、端のドラッグは `BeginResize` で OS に渡す。スナップと最小サイズは OS に任せる。Windows では `WS_CAPTION` を外す。winit がスタイル更新でビットを戻すため、戻っていたら毎フレーム外し直す。タブを切り離したウィンドウも同じ扱いである。
- **タブの切り離し**: セッション (PTY / SSH) はプロセスをまたいで移せない。ドラッグで分けたウィンドウは同じプロセスの egui viewport として描く。子ウィンドウは親の再描画に合わせて描く。
- **単一インスタンス**: 最初のプロセスが待つ。Windows はログオンセッションごとの名前付きパイプ、Linux はランタイムディレクトリの unix socket。後続プロセスはフォルダを 1 行送って終了する。受信側はフォーカス中のウィンドウにローカルタブを足す。
- **更新**: リリースビルドだけが起動後、および設定の「更新を確認」で最新 Release を見る。確認とダウンロードは UI スレッドの外で行う。配布物はメモリに溜めず、ハッシュを計算しながら一時フォルダへ書き出す。Linux の tar.gz もブロック単位で読み、`ikterminal` だけを取り出す。GitHub が付ける SHA-256 と照合してから、画面上または設定ダイアログの `Ver.Up` を押したときに適用し、アプリを終了する。インストーラは完了後にアプリを起動する。終了しただけでは更新しない。Windows の取得は WinHTTP、Linux は rustls である。Windows は `SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe` を起動し、プロセス終了後にサイレントインストーラを実行する。`/DIR` は実行ファイルのフォルダ。全ユーザー向けは `/ALLUSERS`、ユーザー向けは `/CURRENTUSER`。フォルダへ書き込めないときだけ `RunAs` で昇格する。渡すパスは通常の Win32 パスにする。`Start-Process` は `-ArgumentList` の配列要素を引用し直さないため、引数は 1 本の文字列にまとめ、スペースを含む `/DIR` の値は二重引用符で囲む。Linux は実行中のバイナリを置き換える。ウィンドウを隠しているときに更新があれば、トレイのツールチップにバージョンを出す。
- **起動フォルダ**: 引数があるときだけ作業ディレクトリにする。スタートメニュー起動時のカレントフォルダ (System32 など) は使わない。
- **タブのフォルダ名**: ローカルシェルのプロセスから作業ディレクトリを読む。UI は約 0.5 秒ごとに `session` 経由で取得し、`フォルダ · シェル名` とフルパスのホバーを描く。SSH とシリアルは対象外。WSL の Linux 側ディレクトリは読まない。
- **選択の追従**: ドラッグ位置がグリッドの上下にはみ出すと、はみ出し量に応じて表示をスクロールし、選択端をそのセルへ更新する。選択がある状態で文字キーや移動キーを押すと、選択をバッファの最終行まで広げて最下部を表示する。そのキーはシェルへ送らない。コピー、貼り付け、切り取り、Shift+PageUp / PageDown は送る。
- **`ssh` の検出**: Enter の時点でカーソル行 (折り返しを含む) をカーソル位置まで読み、コマンド位置の `ssh` だけを解釈して保留する。カーソル直後の補完候補と、空白を挟んだ右側の表示は含めない。その後の画面の末尾がリモートのシェルプロンプトなら追加を尋ねる。プロンプトが描き直されて `ssh` 以降だけが一致する場合と、コマンド行が消えたあとのプロンプトも成功にする。`user@host:~$` のほか、`host:~$`、`user@host ~ %`、`user@host ~>`、Windows の `>`、単独の `$` `#` `❯` `➜` を認める。右側の表示は無視する。エイリアスはプロンプトのホスト名に `.local` を付け、ホスト名が無ければ入力した接続先のままにする。`HostName` は接続に使った IP のままにする。パスワードの聞き直しは待って、接続拒否などの失敗文言が末尾のままか、元のプロンプトへ戻ったら破棄する。保存は `Document` 経由で、他の行を崩さない。
- **IP のエイリアスの変更**: `app` は SSH セッションが `Running` になったとき 1 回だけ確認する。接続先がそのまま config の IP エイリアスなら、または LAN スキャンで IP エイリアスを保存した直後なら、`login_host` から `sshconfig::local_alias` で候補を作り `ui::alias_dialog` を出す。変更は `sshconfig::rename_host` が `Host` のパターンだけを置き換え、`HostName` が無ければ元の IP を足す。断ったエイリアスはプロセス内で覚える。
- **Bitwarden**: 設定が有効なときだけ、SSH 接続の直前にプロセスを確認する。未起動でエージェントソケットも応答していなければデスクトップアプリを起動し、エージェントが応答してから認証する。Windows はインストーラ版の `Bitwarden.exe` か Microsoft Store の `shell:AppsFolder` アプリ ID で起動し、`openssh-ssh-agent` のパイプを待つ。Linux は `/opt/Bitwarden/bitwarden`、PATH 上の `bitwarden`、`/snap/bin/bitwarden`、または Flatpak の `com.bitwarden.desktop` で起動する。ランチャーは `bitwarden-app` を exec するので、稼働判定は `bitwarden` と `bitwarden-app`。ソケットは `BITWARDEN_SSH_AUTH_SOCK`、`~/.bitwarden-ssh-agent.sock`、Snap と Flatpak の配置の順で、接続できるまで待つ。認証は `SSH_AUTH_SOCK` を試し、別パスなら Bitwarden のソケットも試す。起動したプロセスは別プロセスグループにし、標準入出力は捨てる。
- **シリアル**: ポートの開閉は UI ではなく `backend::serial` が行う。失敗はダイアログに返し、成功したらタブを追加する。
- **タスクトレイ**: 設定が有効なときだけアイコンを出す。閉じる要求は取り消し、ウィンドウを隠す。アイコンの操作は egui の再描画を起こしてから UI スレッドで処理する。「終了」はプロセスを終わらせる。更新は `Ver.Up` で行う。Linux は KSNI (D-Bus) で、GTK はリンクしない。
- **`cursor`**: Enter の時点で SSH セッションのコマンド位置にある単独の `cursor` だけを捕まえる。Enter は送らず、行頭までの入力を消す。パスはプロンプト、OSC、`cd`、接続時の `pwd` の順で絶対パスにする。決まらなければ OSC 1337 で `$PWD` と `$HOME` を一度問い合わせる。起動引数は `cursor --folder-uri vscode-remote://ssh-remote+<接続先><パス>`。接続先は `{"hostName","user","port"}` の JSON の 16 進で、Cursor の Remote-SSH が自分で書く形式と同じ。`user` には `Shared::login_user` (サーバーが受け入れたアカウント) を必ず入れる。`hostName` はセッションの config エイリアス、または同じホスト名・ポート・ユーザーに解決できるエイリアスを config の表記のまま使い、無ければホスト名と `port` を入れる。

## 6. ビルドと配布

バージョンの正は `Cargo.toml` の `version` である。`scripts/version.sh` と `scripts/build-installer.ps1` はここから読む。Windows リソースの `FILEVERSION` はビルド時の `CARGO_PKG_VERSION` から生成する。

- `build.rs` は Windows 向けビルドで、`assets/icon.ico` とパッケージバージョンからリソーススクリプトを生成して埋め込む。ウィンドウアイコンは `assets/icon-64.rgba`。Linux `.deb` のメニューアイコンは `assets/icon-64.png` / `assets/icon-256.png`。
- インストーラは `ikterminal.exe` と同一の `ikt.exe` を置き、インストール先をユーザーの PATH と App Paths に登録する。
- release プロファイルの設定: `opt-level = "s"`、LTO、`codegen-units = 1`、strip。
- `scripts/build-installer.ps1` の処理:
  1. `cargo build --release` を実行する。
  2. `Cargo.toml` のバージョンを `ISCC /DAppVersion` に渡して `installer/ikterminal.iss` をビルドする。
  3. `target/installer/` に出力する。
- `scripts/package-linux.sh` の処理:
  1. `cargo build --release` を実行する。
  2. `objdump -T` で動的シンボルの glibc 版を見る。2.39 より新しい要求があれば失敗する (`binutils` が必要)。
  3. `target/dist/IkTerminal-<version>-linux-<arch>.tar.gz` にバイナリをまとめる (Ver.Up 用)。
  4. `packaging/linux/` の desktop / maintainer scripts と `assets/icon-*.png` から `.deb` を組み立て、`target/dist/IkTerminal-<version>-linux-<arch>.deb` を出力する。`dpkg-deb` が必要。
  5. 実行時は libxcb、libxkbcommon、libxkbcommon-x11、OpenGL を動的に読む。
- `packaging/linux/postinst` は `update-alternatives --install` で `x-terminal-emulator` に優先度 30 で登録する (`prerm` で削除)。他のターミナル (gnome-terminal / xfce4-terminal は優先度 40) より低いため、インストールしただけでは既定にならない。`scripts/set-default-terminal.sh` が `update-alternatives --set` で明示的に切り替える。GNOME は `org.gnome.desktop.default-applications.terminal` の `exec` が `x-terminal-emulator` 固定で、Ctrl+Alt+T もこれを使うため、追加のキーバインド設定は不要。
- 起動引数は `launch.rs` が `Launch { directory, execute }` にまとめる。`-e` は初期ローカルタブの `ShellSpec` になる。単一インスタンス転送はディレクトリ指定のみ。`-e` は既存インスタンスがいても別ウィンドウにする。`--version` / `-V` は `from_args` より前の `version_requested` で検出し、`instance::attach` を呼ばずに終了する。
- apt リポジトリ (GitHub Pages)
  - 公開鍵は `packaging/linux/apt/ikterminal.gpg`。秘密鍵はリポジトリに入れず、GitHub secret `APT_GPG_PRIVATE_KEY` に置く。鍵の作成は `scripts/generate-apt-key.sh`。
  - `scripts/apt-repo.sh` が `pool/` / `dists/stable/` と署名 (`InRelease` / `Release.gpg`) を組み立てる。
  - Pages は `gh-pages` ブランチから配信する。URL は `https://kenitp.github.io/IKTerminal`。
- GitHub Actions
  - `Build` は push と pull request で clippy とテストだけ行う (配布物は作らない)。`concurrency` で同 ref の途中実行を打ち切る。
  - `package.yml` の matrix は `ubuntu-24.04` (配布物を作る)、`ubuntu-26.04` (ビルド検証のみ、`matrix.publish: false` で配布物を作らない)、`windows-latest` の 3 つ。Linux 配布物は `ubuntu-24.04` だけが作る。glibc 2.39 にリンクし、Ubuntu 24.04 以降で起動する。新しい Ubuntu でビルドすると libm の `GLIBC_2.43` (`acosf` / `atan2f`) を要求し、24.04 では起動できない。`scripts/package-linux.sh` は要求 glibc が 2.39 を超えたら失敗する。
  - `Release` は配布が必要なときだけ `package.yml` でインストーラ / `.deb` / `.tar.gz` を作る。Rust は `Swatinem/rust-cache`、Linux の apt 依存と Windows の Inno Setup もキャッシュする。Rust のキャッシュは `matrix.os` ごと、かつ `Build` 用と `Release` 用で分け、`Release` では依存クレートのリリースビルドを再利用する。
  - `Release` は `main` への push で動く。`version` が push 前のコミットと異なり、GitHub Release `v<version>` が無いとき、先にそのコミットへタグを push してから Release を作る。コミット SHA を `target_commitish` にすると、そのコミットがブランチ先頭やタグでなく、かつワークフローファイルの変更を含むとき、`GITHUB_TOKEN` では作成が拒否される。失敗した実行の再実行と、手動実行は、Release が無いときに作る。続けて `apt` ジョブが `.deb` を `gh-pages` の apt リポジトリへ取り込む。
