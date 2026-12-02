# 沒有值需要的認領，拿掉（Q-150）

探針：**本卡沒有新探針**。行為不變，寫不出「在 v0.149.0 紅、修好變綠」的探針；受理以「與 v0.149.0 逐行相同」為準（§4）。守住 Q-142 那些行為的既有探針都在全樹裡，必須保持綠：`a_record_written_inside_is_one_node_probe_test`（Q-142）、Q-138 到 Q-143 各支、Q-126 探針、`a_name_spread_in_probe_test`。
佇列：`nlang-spec/meta/WORK_QUEUE.md` §3「2026-12-02 — 開 Q-150」；Inbox `I-325`。
裁定：**沒有**。不改任何行為，不改規格。

---

## 0. 判準

*   **Q-142 的認領整個拿掉**：`force_once` 開頭那一處呼叫、`read_in_written_records`、它的快取 `WRITTEN_IN`（含 `forget_kept_records` 裡清它的那一行），以及只有它用的輔助函式。
*   **什麼行為都不變**：全樹、conformance、身分紅線、IO 根、整套盤點 `cand149` 的讀數、四十份掃描，都與 v0.149.0 逐行相同；成本不變差。
*   **不動別的**：`PROJECTING_ROOT`（Q-138）另有兩個讀者，留著；其餘程式碼一字不改。

## 1. 要拿掉的是什麼；為什麼可以拿

**Q-142**（tools `61cd8ed`，`lib.rs` +247 行）：讀回來的配方會閉包住它寫下時的框；其中一個可能是寫在節點裡、以「造出它的配方」存下的記錄，讀回來沒有記錄擁有那個框，所以沒有節點。認領就是：提交投影根時，在 `force_once` 開頭去讀那個節點的欄位，把閉包裡那個框換成它給出的記錄的框。

**Q-143 之後**：讀惰性效應欄位的定義存語法，提交經根讀那一欄，閉包裡不再有沒有節點的框。Q-143 的變異 mG（拿掉呼叫）沒有一支探針紅，開了 `I-325`。

**量**〔`acc/q325`，`q140-ref` detach 在 v0.149.0；紀錄 `run.out`、`run2.out`〕：
*   **碰得到**：插樁在每次進入認領時比較前後值的 `content_hash`。全樹進入 82971 次，`cand149` 進入 38882 次。
*   **從不改變值**：兩邊都**全是 `same`，`changed` 0**。
*   **拿掉呼叫**（只拿掉那一處，其餘留著）：
    *   `cand149` 555 行讀數與 v0.149.0 相同（只差 `random` 的根與行程號），`mcmp`、`tcmp` 0 行；
    *   conformance 213／213；紅線、IO 根相同；
    *   全樹 3085／1：紅的是並發競態探針 `a_commit_that_ate_what_it_never_read::r3`。拿掉的建置與 v0.149.0 各重跑 30 次都 30／30 綠，歸不到拿掉；另開 `I-339`。

## 2. 依據；位址

*   依據：無新條文。拿掉的程式碼不兌現任何現行的不變式——它兌現的（Q-142：寫在記錄裡的記錄是一個節點）自 Q-143 起由別的路徑兌現，Q-142 的探針照綠。
*   **會變的**：無。
*   **不動的**：全部；見 §4。
*   規格：不改。

## 3. 射程＝不變式（不是機制）

*   **R1 拿乾淨**：Q-142 加進 `lib.rs` 的東西，凡是只為認領存在的，都不在了：呼叫、`read_in_written_records`、`WRITTEN_IN` 與清它的那一行、`WrittenIn`、`written_in`、`found_written_in`、`closes_over_a_frame_with_no_node`、`holds_node`、`written_fields`、`frame_fields`、`literals_reading_as`、`field_written_as`、`records_reading_as`、`own_frame`。每一個在拿掉前都要 grep 過沒有別的讀者。
*   **R2 不多拿**：`PROJECTING_ROOT`（Q-138）留著：提交投影根時設、結束時清；另有兩個讀者——`force_once` 裡 Q-140 那一處（讀回來的根的欄位沒有框，就以投影中的根為它的節點），與 `resolve_path` 裡 Q-134 的座標記憶條件。`frame_node`、`is_meet_frame` 等 Q-142 之前就有的函式留著。
*   **R3 編譯警告不增**：與 v0.149.0 同一組警告（數目與內容）。拿掉之後若有函式變成沒有呼叫者，代表 R1 沒拿乾淨或 R2 拿多了。
*   **R4 行為逐行相同**：見 §4。
*   **探針外（驗收時量）**：`acc/inv149/cand149.py` 整套對 v0.149.0；四十份掃描對 `pre149`；`acc/q325` 的插樁不必重做。

## 4. 紅線（今天綠，必須保持綠）

*   全樹 **342 個目標、3086 通過、0 失敗**（`--no-fail-fast`；並發競態探針 r3 若單次紅，重跑那一支並在 §8.6 寫明次數，見 `I-339`）。
*   conformance（`nlang-spec` 的 `local`，**新的空目錄裡跑**，前後印 `ls -A | wc -l`）213／213；交叉編譯 `cargo check --release --offline -p oo -p nlang-interpreter -p nlang-parser --target x86_64-pc-windows-gnu` **0 error**。
*   身分紅線（`acc/q132/r1/red127.sh`）與 v0.149.0 逐行相同；IO 鏈 N=2000 的根 `577a47a8feb1021a`。
*   **整套盤點 `cand149.py` 的讀數與 v0.149.0 逐行相同**（只許 `random` 的根與行程號不同）；`mcmp.py`、`tcmp.py` 0 行（同一台機器交替量）。
*   **四十份掃描**（`acc/pre149` 那一套）對 `pre149` 逐行相同（只許 `q117/outside` 的亂數根不同）。

## 5. 必答（請在交付報告裡回答，逐題）

*   **Q1**：你拿掉了哪些東西？每一個，你怎麼確認它沒有別的讀者？
*   **Q2**：`PROJECTING_ROOT` 為什麼留著？它的讀者各在做什麼？
*   **Q3**：拿掉的行，與 Q-142（`61cd8ed`）在 `lib.rs` 加的行，是不是同一批？不是的話差在哪。
*   **Q4**：§4 每一項的數字；編譯警告的數目與 v0.149.0 比。

## 6. 明文不在射程內

*   **`I-339`**：並發提交的競態探針偶爾開火（20 個提交裡 1 個說 `Nothing to commit`）。不在本卡；也不得為了讓它穩定而改探針。
*   **順手的整理**：拿掉之後旁邊的程式碼、註解、命名一字不改（`forget_kept_records` 的註解提到「records kept as one value」，那是 Q-126 的，不是認領的，留著）。
*   `I-337`、`I-338`、`I-126`、`I-330`、`I-327`、`I-336`、`I-334`、`I-069`、`I-331`、`I-044`、`I-320`、`I-319`、`I-052`。

## 7. 探針完整性

*   本卡沒有新探針，也不得改任何既有探針。
*   驗收方會在交付上重量 §4 每一項，並對參考逐位元組比 `lib.rs`。

---

## 參考實作；驗收方的量測

*   **參考實作**（tools 分支 `q150-ref`，`d4dafe4`（v0.149.0）之上一個提交 `ee8f9d4`；`lib.rs` **−247**，沒有加任何一行）：
    *   拿掉的行與 Q-142 `61cd8ed` 在 `lib.rs` 加的行，作為行的多重集合**完全相同**。
    *   編譯警告 21 條，與 v0.149.0 的標籤建置同一組（去掉行號逐條比）。
    *   拿掉的方法：`acc/q150/rm.py`（按錨點刪五段、一行）。
*   **驗收關**（`acc/q150/gate.sh`，紀錄 `gate.out`）：
    *   全樹 **342 個目標（339 個 `Running`、3 個 `Doc-tests`）、3086 通過、0 失敗**；
    *   conformance **213／213**（空目錄前後 0）；
    *   身分紅線與 v0.149.0 逐行相同；IO 鏈 N=2000 的根 `577a47a8feb1021a`；
    *   交叉編譯 0 error。
    *   **整套盤點** `cand149.py`：555 行；`mcmp.py`、`tcmp.py` **都是 0 行**。讀數與 v0.149.0 的 20 行差異只有：版本字、四千長引用鏈溢位訊息裡的行程號、`self a` 那格配置失敗訊息的位元組數、`random` 三格的根（`acc/q150/gate_cand.diff`）。
    *   **四十份掃描**（`acc/pre150`，對 `pre149`）：只差 `q117/outside` 的亂數根，其餘逐行相同。
*   **變異**：本卡沒有探針，沒有變異可跑。R1、R2 的守衛是編譯器：留下任何一個只為認領存在的輔助函式，就多一條「never used」警告（R3）；多拿 `PROJECTING_ROOT`，編譯不過。行為的守衛是 §4 的逐行相同與既有探針。

---

## 8. 交付回報（交付方填；本行以上一字不得動）

### 8.1 射程逐項對照

引擎是 `q150-ref` `ee8f9d4` 的 `lib.rs`，整檔抄入。探針沒有改。

*   **R1。** 只為認領存在的都拿掉了：`force_once` 開頭那一處呼叫、`read_in_written_records`、`WRITTEN_IN` 與 `forget_kept_records` 裡清它的那一行、`WrittenIn`、`written_in`、`found_written_in`、`closes_over_a_frame_with_no_node`、`holds_node`、`written_fields`、`frame_fields`、`literals_reading_as`、`field_written_as`、`records_reading_as`、`own_frame`。拿掉前每個名字的讀者見 Q1。抄入的檔裡這些名字出現 0 次。
*   **R2。** `PROJECTING_ROOT` 留著，讀者見 Q2。`frame_node` 留在 `lib.rs`，`is_meet_frame` 留在 `value.rs`。`forget_kept_records` 的註解仍是 Q-126 那句。
*   **R3。** 拿掉前後，去掉行號，警告逐條相同，順序也相同。Linux 的 `^warning:` 21 條：解譯器 18 條（`cargo fix` 13）、`oo` 1 條，另兩條是 cargo 的 generated 摘要。Windows 解譯器 19 條（`cargo fix` 14）、`oo` 1 條。兩邊 `^error` 0。
*   **R4。** 見 §8.6。全樹第二、三輪是 342 個目標、3086 通過、0 失敗。第一輪有一支同儕 advertise 回 `#peer_closed`，單獨重跑通過。`I-339` 的 r3 三輪都沒有紅。身分紅線只差版本字。IO 根 `577a47a8feb1021a`。`cand149` 555 行，`mcmp` 0 行，`tcmp` 0 行。四十份掃描只差 `q117/outside` 的亂數位址。

### 8.2 順手改動（逐項指名）

只動 `lib.rs`。相對開工單 `aa50661`（引擎與 `d4dafe4`、`e0177c3` 相同）是 +0／−247。blob `a66f0103c88601e7aec6473d532370077c20df1e`，與 `ee8f9d4` 逐位元組相同。沒有 `rustfmt`。oo 仍是 0.149.0，interpreter 與 parser 仍是 0.2.2。旁邊的註解與命名留著。

### 8.3 工單哪裡是錯的

沒有。工單寫的 21 條警告就是這台機器上 v0.149.0 的 Linux `^warning:` 條數，拿掉之後仍是這 21 條。全樹的 342 個目標、339 個 `Running`、3 個 `Doc-tests`、3086 通過，在第二、三輪成立。

### 8.4 工單指名要你回答的問題

**Q1。** 拿掉前在 `nlang-tools` 的 `*.rs` 以詞邊界搜。下面每個名字只出現在 `lib.rs`，呼叫都在認領自己裡面。

*   `read_in_written_records`：定義，以及唯一呼叫，在 `force_once` 開頭（原 4532）。
*   `closes_over_a_frame_with_no_node`：定義，以及那個條件（原 4531）。
*   `WRITTEN_IN`：定義、`written_in`、`found_written_in`，以及 `forget_kept_records` 裡清它的一行（原 588）。
*   `WrittenIn`：`written_in`、`found_written_in`、`read_in_written_records`。
*   `written_in`：定義，呼叫在 `read_in_written_records`（原 4723、4755）。
*   `found_written_in`：定義，呼叫在 `read_in_written_records`（原 4738、4761、4785）。
*   `holds_node`：自身遞迴，外部呼叫在 `read_in_written_records`（原 4774）。
*   `written_fields`：`frame_fields`、`records_reading_as`、`read_in_written_records`（原 4730）。
*   `frame_fields`：`field_written_as`、`read_in_written_records`（原 4724、4759）。
*   `literals_reading_as`：自身遞迴，外部呼叫在 `field_written_as`（原 786）。
*   `field_written_as`：定義，唯一外部呼叫在 `read_in_written_records`（原 4758）。
*   `records_reading_as`：自身遞迴，外部呼叫在 `read_in_written_records`（原 4778）。
*   `own_frame`：定義，呼叫在 `read_in_written_records`（原 4735、4780）。

抄入的檔裡這些名字是 0 次。

**Q2。** `PROJECTING_ROOT` 是 Q-138 的旗標：提交投影根時設上，投影結束時清掉。另外兩個讀者還在。`force_once` 裡 Q-140 那一處：讀回來的根的欄位沒有框，就以投影中的根為它的節點。`resolve_path` 裡 Q-134 的座標記憶：工作集正在提交，或正在投影根，同一個座標在這一次觀察裡是一個值。認領也讀過這個旗標，那一處隨函式一起拿掉了。

**Q3。** 是同一批。`61cd8ed` 在 `lib.rs` 加 247 行、刪 0 行。`ee8f9d4` 相對 `d4dafe4` 刪 247 行、加 0 行。兩批行的多重集合相等。

**Q4。** 數字在 §8.6。警告與 v0.149.0 的比較：拿掉前的 `cargo check` 就是開工單上的 v0.149.0 引擎（`20:15:03`–`20:15:11`），拿掉後（`20:15:12`–`20:15:19`）去掉行號逐條相同，順序也相同。Linux 解譯器 18 條、`oo` 1 條；Windows 解譯器 19 條、`oo` 1 條。四次檢查 rc 都是 0，`^error` 0。

### 8.5 探針

本卡沒有新探針。既有探針沒有改。

### 8.6 數字

主機 `gali-pc-26`，rustc 1.96.1。快照 `/home/gali/tmp/q150/oo`：inode 36725839，nlink 1，12302136 位元組，sha256 `f6fb3c4355b64a847c37ade5fe75582613c81827b45e70e88223c4d22441db91`。印出 `oo v0.149.0-1502-gaa50661`。建置當下 `git describe` 是 `v0.149.0-1502-gaa50661+`。二進位沒有 `+`：`oo` 的建置腳本在抄入之前的乾淨樹上跑過，抄入 `lib.rs` 沒有讓它重跑。沒有為了這一行重編。v0.149.0 極 inode 36728558，nlink 2，12338384 位元組，sha256 `91248a9b7bb9330b6d83eefe330838552903e4de49034cc82af3c4ccbbdc8aa5`，印出 `oo v0.149.0`。鏈結束時仍是這顆。

全樹 `cargo test --release --offline --workspace --no-fail-fast`，位址空間 16 GB。

*   第一輪 `20:15:19`–`20:32:05`，rc 101。327916 位元組，raw `dbc06a1815e2a9ed0cc0b5fd3d7b525e319c3d8ed5bc6d18cdb42e2790aeecbc`，norm `c9684801e0ba7063588bd1e36aaadd84ab71853234973b1bd536e7f9b96a1733`，4112 行。results 342，passed 3085，failed 1，test_ok 3085，Running_lstrip 339，running 342，error_prefix 2，BrokenPipe 0，panicked 1。失敗的是 `what_it_says_is_what_happened_probe_test::r13_an_accepted_peer_is_recorded_or_the_command_says_it_was_not`：advertise 回 `Error: #peer_closed`。`21:44` 單獨重跑這一支，rc 0，0.19 秒。
*   第二輪 `20:32:05`–`20:47:58`，rc 0。327016 位元組，raw `23059adc8fb8c53b5e8f91c523e8ca9e31a9471ed64dc65d70e2778b6d0ff05c`，norm `103ff01bad2ac3ed5ef3774c8a84038378591c094e1cf371016f6c12ec6f17a0`，4112 行。results 342，passed 3086，failed 0，test_ok 3086，Running_lstrip 339，running 342，Doc-tests 3，error_prefix 0，BrokenPipe 0，panicked 0。
*   第三輪 `20:47:58`–`21:03:47`，rc 0。327024 位元組，raw `b05b4adfb899ef1f73624798791a8a47b02f84bd481f610ab6ddd85afc9743fe`，norm `0b0d3762d6daada1741397cd005496084c137b69dda821655d69471ce75fbb82`，4112 行。與第二輪一樣 342／3086／0。

`I-339` 的 `r3_a_consumed_working_set_is_not_reported_as_empty` 三輪都沒有紅。

Conformance，空目錄 `/home/gali/tmp/q150/conf.d/plain`，`21:03:47`–`21:03:56`：前 0、後 0、rc 0，213／213。

身分紅線與 v0.149.0 只差第一行的版本字。根：`x: 0` `b74d775816f6b5be6cc152577b7556f6c8fdcc63433b0e31068cc2484a94ae0f`；dependency `c96c29378c9395936ea4999db37e9b6a28291b57a47d4c016ca3cdf6833fed3b`；layout=9，encoding=11；`v: 1 + 1` `df91a8ad239ea8727c3a03a71eb4b0a787312b92306db4d8b124a73faaf40199`；`q: { a: 1 + 1 }` `a3b26d08258e009a474583ee1da1b76935aae0f11cb134ba541eecba7b185945`；`f: (x -> x + 1)` `258a1a08adfd0340cdbe103e4f4851bea107a67e298e72d6679badc0595bfd1f`；`k: { a: 1, _: 9 }` `420a0c9f4592b49ace8c8aacec690fd0a70953b1bd2158260e68c3acce710d9e`。IO 鏈 N=2000，兩邊都是 rc 0、根 `577a47a8feb1021a`（這次 `21:03:58`–`21:04:37`，v0.149.0 `21:04:37`–`21:05:16`）。

盤點 `cand149.py`：這次 `21:05:16`–`21:20:18`，v0.149.0 `21:20:18`–`21:35:24`。兩邊 555 行、rc 0。`mcmp.py` 0 行，`tcmp.py` 0 行。`inv149/wd` 前後都是 0。

去掉時間、MB、版本字、以及 `memory allocation of N bytes` 這句之後，還差下面這些。兩邊的結束碼與讀到的值相同。

*   四千長引用鏈，兩邊 rc 134。溢位訊息裡的數字 `1106868` → `1087138`。
*   `self a`，兩邊演化 rc 0、提交 rc 0。配置失敗訊息裡的位元組數 `75` → `1520`，截到固定寬度之後尾巴是 `failed not` 與 `failed n`。
*   三格 `random` 的根：`80aecb6c96fb` → `322db0fe5104`，`15c7525f9b48` → `70c03d7e6ace`，`007518af8a10` → `47f368236ea0`。讀數都是 `#true`。

四十份掃描 `21:35:24`–`21:42:59`，rc 0，40 份對 `pre149`。去掉時間、MB、版本字之後，39 份逐行相同。`q117/outside` 有兩行的位址不同，讀數仍是 `2` 與 `2 ;; %effect: #nondet`：`effect then reader`、`effect reader same file`。

### 8.7 你認為需要改規格之處

無。

## 9. 驗收（驗收方填）

### 9.1 驗收（2026-12-02，交付 `0d351cd`）：**受理**

交付的 `lib.rs`（blob `a66f010`）與參考 `ee8f9d4` 逐位元組相同（`git diff ee8f9d4 0d351cd -- crates/` 空）。相對工單只多了本文件 §8；§8 以上一字未動；沒有改任何探針。

驗收方在交付上重建（`q140-ref` 工作樹 detach 在 `0d351cd`，乾淨，自己的 target；二進位印 `oo v0.149.0-1503-g0d351cd`；腳本 `acc/q150/acc.sh`，紀錄 `acc.out`）：
*   **全樹** rc 0：342 個 `test result:`（339 個 `Running`、3 個 `Doc-tests`），通過 3086、失敗 0。
*   **編譯警告**：21 條，去掉行號與 v0.149.0 的標籤建置同一組。
*   **conformance** 213／213，空目錄前後都是 0；身分紅線與 v0.149.0 相同；IO 鏈 N=2000 根 `577a47a8feb1021a`；Windows 0 error。
*   **盤點** `cand149` 555 行，對 v0.149.0 的 `mcmp`、`tcmp` 都是 0 行；讀數的 20 行差異只有版本字、四千長引用鏈溢位訊息裡的行程號、`self a` 那格配置失敗訊息的位元組數、`random` 三格的根。
*   **四十份掃描**（`acc/acc150`，對 `pre149`）：只差 `q117/outside` 的亂數根。

**交付方第一輪全樹紅的那一支**（`what_it_says_is_what_happened_probe_test::r13_an_accepted_peer_is_recorded_or_the_command_says_it_was_not`，advertise 回 `#peer_closed`）：
*   它起一個同儕伺服器再 advertise，不經過值的強制；認領拿掉與否碰不到這條路。
*   驗收方在交付上單獨重跑 30 次，30／30 綠；本輪全樹也綠。偶發，與本卡無關；收尾時開 Inbox（`#peer_closed` 是 D78：連上後在回答前關閉——測試伺服器的時序，還是同儕路徑的競態，原因未查）。

**交付方的答案**：Q1 逐名列出拿掉前的讀者，與參考一致；Q2 `PROJECTING_ROOT` 兩個讀者說對了；Q3 多重集合相等；Q4 警告逐條同。§8.3、§8.7 是「無」，驗收方同意。

**收尾要寫的**（切版時，驗收方）：
*   **破壞性**：無。
*   **增量**：無（行為不變）；`lib.rs` −247。
*   **規格**：條文不動。
*   **Inbox**：`I-325` 關；開卡時新開 `I-339`；驗收新開一列（r13 的 `#peer_closed` 偶發）。
