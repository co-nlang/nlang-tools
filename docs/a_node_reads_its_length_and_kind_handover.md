# 一個節點讀得出自己的長度與種類（Q-160）

探針：`crates/oo/tests/a_node_reads_its_length_and_kind_probe_test.rs`（不得修改；`e7d00e6`、`0915ad6`，blob `f3da109`）。
佇列：`nlang-spec/meta/WORK_QUEUE.md` §3「2026-12-07 — 開 Q-160」；Inbox `I-352`。
裁定：無新裁定（兌現已寫的條文；規格兩處說法不一的地方，見 §2，照位階讀）。

---

## 0. 判準

*   **`%len`**（自省屬性，由引擎在觀測時算，`SPEC_09` §6、§6.1；`SPEC_03` §5.5）：
    *   清單與元組（數值 Combo）的 `%len` 是 **最大索引 + 1**，空的是 `0`（`SPEC_03` §5.5；元組具備固定 `%len`，§5.3）；
    *   字串的 `%len` 是**字元數**（`SPEC_09` §6「容器長度或字串字元數」）——與 `~%Str./chars` 切出來的個數相同（`"héllo"` ⟹ `5`、`"中文字"` ⟹ `3`）；
    *   讀得到的 `%len` 是一個整數：可以拿來運算、比較、寫進檔案。
*   **`%kind`**（衍生屬性，觀測時確定，`SPEC_05` §4）：節點沒有寫明 `%kind` 時，依序推斷——
    *   `#logic`：箭頭、表（`%morphism`、規則）；
    *   `#type`：型別（`@` 標記、`%super`；檔案裡宣告的 `@User: { name: @str }` 也是）；
    *   `#data`：有 `%val` 的節點（混血）與原子（`SPEC_03` §4「Data `x: v` ⟹ `{ %val: v, %kind: #data }`」）；
    *   `SPEC_03` §4 指名的形：元組 `#tuple`、清單 `#list`、Enum（poset）`#enum`；
    *   其餘（一般記錄、空記錄、封閉記錄、以數字為鍵的記錄）`#combo`。
    *   寫明的 `%kind` 照寫的答（`SPEC_05` §4 #2）。
*   **檔案與 `oo eval` 同答**；`<<x>>.%f` 與 `x.%f` 同答（`SYNTAX_07` §4 #3 的標準寫法是前者）。
*   **讀不寫**：`%len`、`%kind` 是讀的時候算的，不進倉——持有清單、元組、字串、記錄、poset 的檔案，根與 v0.159.0 相同。

## 1. 缺陷（量 v0.159.0；v0.158.0、v0.157.0、v0.150.0、v0.119.0 逐格相同，`acc/inv158/rday10.py`、`acc/q160/s1.py`、`s2.py`）

| 形 | v0.159.0 | 參考 |
| :-- | :-- | :-- |
| `<<[1, 2, 3]>>.%len`（檔案、`oo eval`）、`_.l.%len`、`[1, 2, 3].%len + 1` | `_` | `3`、`3`、`4` |
| `<<[]>>.%len`、`[1, _]`、`[[1], [2, 3]]`、`~%List./reverse ([1, 2, 3])` 的 `%len` | `_` | `0`、`2`、`2`、`3` |
| 元組 `(1, "a", #t)`、字串 `"abc"`、`""`、`"héllo"`、`"中文字"` 的 `%len` | `_` | `3`、`3`、`0`、`5`、`3` |
| `SYNTAX_08` §3 `len: <<[1, 2, 3]>>.%len` 照寫提交、讀 `_.len` | `_` | `3` |
| `%kind`：記錄、空記錄、封閉記錄、`{ 0: 1, 1: 2 }` | `_` | `#combo` |
| `%kind`：元組；poset（檔案裡、`~P` 宣告、`oo eval`） | `_` | `#tuple`；`#enum` |
| `%kind`：字串、整數、浮點、標籤、`()`、混血 `1 & { name: "A" }`、`1 \| "a"` | `_` | `#data` |
| `%kind`：檔案宣告的 `@User: { name: @str }`；`SYNTAX_07` §3 `kind: <<@User>>.%kind` 照寫 | `_` | `#type` |

**對的（照舊）**：清單 `%kind` ⟹ `#list`、箭頭 `#logic`、`@int` `#type`、寫明的 `%kind`；記錄與數字的 `%len` ⟹ `_`；寫明的 `%len: 7` 讀 `7`；`~%List./len` ⟹ `3`；`%id`；所有根。

**成因**（驗收方量）：`%len` 引擎沒有在任何地方算——只有清單內建（`build_list_value`，`builtins/list.rs`）在它建的清單裡**存**一個 `%len` 欄（量出來 `~%List./reverse` 的清單讀起來仍是 `_`，原因未查）。`%kind` 只在建構時存在清單、箭頭、型別標記裡；讀欄位（`lib.rs` `navigate_segments_unmarked`）在記錄裡找不到 `%kind`、`%len` 就落到開放缺鍵（`_`），原子則落到 `_` 那支。同一個函式裡 `%id`、`%effect`、`%super` 已經是在讀的時候算的。poset 存進倉之後 `relations` 不見了，只剩各成員 `"#a": #a ;; %rank: 1`（`<=>` 照樣對，靠 `%rank`）。

## 2. 依據；位址

*   依據：`SYNTAX_07` §3、§4 #3；`SYNTAX_08` §3；`SPEC_03` §4、§5.3、§5.5；`SPEC_05` §4；`SPEC_09` §6、§6.1；`SPEC_08` §1。
*   **規格裡兩處說法不一，照位階讀**：
    *   一般記錄的 `%kind`：`SPEC_05` §4（沒有 `%val`、沒有前綴 ⟹ `#combo`）與 `SPEC_09` §6（創世預設 `#combo`）一致；`SYNTAX_07` §3 的註解 `<<user>>` ⟹ `%kind: #data` 與之不符。SYNTAX 位階在 SPEC 之下（`SYNTAX_00`），照 `#combo`；收尾時改 `SYNTAX_07` 那行註解（編輯性）。
    *   清單、元組、Enum 的 `%kind`：`SPEC_05` §4 的推斷只列四種，`SPEC_03` §4 的同構表指名 `#list`、`#tuple`、`#enum`；引擎本來就答清單 `#list`，照 `SPEC_03` §4 的指名。
*   **會變的**：上表各形的讀數；寫進檔案的讀數（`n: <<[1, 2, 3]>>.%len`）那幾格的根；既有釘 `pin_meta_reads_stay_open` 的 `%kind` 那一行（§4）。
*   **不動的**：沒有讀 `%len`、`%kind` 的檔案的根（r4）；conformance；身分紅線、IO 根；`~%List./len`、`~%Str./len`。
*   規格：`SYNTAX_07` §3 一行註解（收尾時，驗收方）。

## 3. 射程＝不變式（不是機制）

*   **M1 清單、元組、字串讀得出 `%len`**（r1）：結構態與坍縮態；空的、含 Top 的、巢狀的、內建建的；字串照字元數；讀數可運算、可比較、可寫進檔案；`SYNTAX_08` 那行照寫；聯集逐支。照舊的：記錄與數字沒有 `%len`、寫明的 `%len` 照寫的讀、`~%List./len`。
*   **M2 每一種節點讀得出 `%kind`**（r2）：`SPEC_05` §4 的推斷與 `SPEC_03` §4 的指名；poset 存進倉再讀回來仍是 `#enum`；從 poset 取出的標籤放進記錄，記錄是 `#combo`；`SYNTAX_07` 那行照寫。照舊的：清單、箭頭、內建型別、寫明的 `%kind`。
*   **M3 `oo eval` 與檔案同答**（r3）。
*   **M4 讀不寫**（r4）：持有清單、元組、字串、記錄、poset 的檔案，根是 v0.159.0 的。
*   **這個規則的每個入口**：讀一個節點元欄位的每一條路——檔案裡的路徑、`<<…>>`、`oo eval` 的字面、管道與施用的結果、聯集逐支。若你找到另一條讀元欄位的路答得不一樣，**請在 §8.3 指名**。

## 4. 紅線（今天綠，必須保持綠）

*   本探針的對照格（標「as v0.159.0」）與 r4；所有既有探針與 conformance——**只有一處例外，照下面改**：
    *   `crates/interpreter/tests/cocoon_eigenstate_probe_test.rs` 的 `pin_meta_reads_stay_open` 釘 `cc: {{ a: 1 }}` 的 `cc.%kind` ⟹ `_`（`0f5c694`，2026-07-16）。它的註解寫明意圖：「`%`-meta 是另一條軸，本徵態的 ⊥ 不得吞掉它」——要擋的是 ⊥，不是要 `_`。`%kind` 照 `SPEC_05` §4 在觀測時推斷之後，Cocoon 讀 `#combo`（與 Cocoon 的 `.%effect` 讀 `#pure` 同理，`SPEC_08` §4.1），仍不是 ⊥。改成 `#combo`，`%cause` 那一行不動；參考 `b90e78b` 就是這樣改的（+3／−1，加兩行註解）。**這個釘之外，不得動任何既有探針。**
*   全樹、conformance（`nlang-spec` 的 `local`，**新的空目錄裡跑**，前後印 `ls -A | wc -l`）、交叉編譯 `cargo check --release --offline -p oo -p nlang-interpreter -p nlang-parser --target x86_64-pc-windows-gnu` **0 error**。
*   身分紅線（`acc/q132/r1/red127.sh`）與 v0.159.0 逐行相同；IO 鏈 N=2000 的根 `577a47a8feb1021a`。
*   **整套盤點沒有一格比 v0.159.0 慢逾 25％、大逾 25％**（`acc/inv159/cand159.py`，同一台機器、**兩個建置同時跑**）；三支「成本要線性」的探針綠。

## 5. 必答（請在交付報告裡回答，逐題）

*   **Q1**：v0.159.0 讀 `%len` 為什麼是 `_`？`builtins/list.rs` 的 `build_list_value` 存了 `%len`，為什麼 `~%List./reverse ([1, 2, 3])` 的 `%len` 在 v0.159.0 也讀 `_`？
*   **Q2**：poset 存進倉之後少了什麼、多了什麼？讀回來的 poset 你怎麼認出它是 `#enum`，又怎麼不把「從 poset 取出的標籤放進記錄」當成 poset？參考的「每個成員在自己拼法的鍵下」那條守衛，驗收方找不到一個讓它承重的形（變異 mP 存活）：經路徑取出的標籤印 `{ m: #a ;; %rank: 1 … }`，拿掉守衛仍讀 `#combo`。為什麼？那條守衛該留還是該拿掉？
*   **Q3**：`%kind` 推斷裡判斷型別的那一支（使用者宣告的欄位結構型別）會不會強制欄位？一個大記錄讀 `%kind` 的成本是多少？
*   **Q4**：你的修法讓哪些讀數變了、哪些根變了？確認沒有讀 `%len`、`%kind` 的檔案根不變（r4 之外，`cand159.py` 的根格）。
*   **Q5**：整套盤點 `cand159.py` 與 v0.159.0 **同時跑**的 `mcmp`、`tcmp`；三支成本探針的秒數。

## 6. 明文不在射程內

*   **記錄與區間的 `%len`**：`QUICK_REFERENCE` 寫「容器、字串或區間的長度」，`SPEC_03` §5.5 只寫數值 Combo——記錄的 `%len` 是鍵數還是不定義、區間的 `%len` 是什麼，要一個裁定，本卡不碰（照舊讀 `_`）。
*   `%kind` 在不同種類的聯集（參考上 `[1] | (1, 2)` 答 `#list | #tuple`，照路徑逐支）、Top、⊥、根（`<<_>>` 在檔案裡讀 `_`，兩極同，另記）上的答案。
*   `~%Str./len` 數的是位元組（`"héllo"` ⟹ `6`；規格沒寫這支要數什麼，另記）；`~%List./len` 給元組答未施用的內建（`I-096` 的同族）。
*   欄位裡的型別經路徑讀元欄位：`q: { t: @int }` 的 `<<_.q.t>>.%name`、`.%kind` 讀 `_`（兩極同，另記）。
*   **寫成另一個名字的名字，以結構態讀**：`x: { a: 1 }`、`q: _.x`（或 `{ ..._.x }`、`_.x & { c: 1 }`）之後 `<<_.q>>.a` 讀 `_`——一般欄位也是，不只元欄位（兩極同，`acc/q160/surv3.py`；另記）。`<<_.q>>.%kind`、`.%len` 在這裡讀 `_` 是同一件事；坍縮態 `_.q.%kind` 答得對。
*   `r""`、`b""`、`p""` 等非字串字面的 `%len`；`%len` 的寫入協商（`SYNTAX_08` §5 #1）。
*   `<<x>>` 的顯示不帶 `%id`、`%kind`（`SYNTAX_07` §3 的 `a2` 註解）。

## 7. 探針完整性（沒有 `#[ignore]`：紅就是紅）

*   r1：18 格目標、4 格對照；r2：19 格目標、4 格對照；r3：11 格目標、1 格對照；r4：5 格，全是對照（防「存進去」的做法）。
*   **校準**：v0.159.0 錯 18／22、19／23、11／12、r4 0／5，錯的全是目標格，對照格 0 格錯；參考 4／4。第一版（`e7d00e6`）少三格，兩個變異存活（見變異表），`0915ad6` 補上寫過尾巴的清單（`l.4: 5` ⟹ `%len` `5`；`<<[1, 2] & { 4: 5 }>>.%len` ⟹ `5`）與經路徑取出、帶 rank 的標籤（`#combo`）。

## 參考實作；驗收方的量測

*   **參考實作**（tools 分支 `q160-ref`，`85f9231`（v0.159.0 tie-back）之上：`e5e57e7`（`crates/interpreter/src/lib.rs` **+79**）、`b90e78b`（§4 那一個釘，+3／−1））：
    *   **做法**：`navigate_segments_unmarked` 裡，節點沒有存 `%len`、`%kind` 時當場算——與同一個函式裡的 `%id`、`%effect`、`%super` 同一種做法。
        *   原子（Top、⊥ 之外）：`%kind` ⟹ `#data`；字串的 `%len` ⟹ `chars().count()`。
        *   Combo，欄位查不到時：`%len`——清單（`%kind: #list`）或元組形（封閉、非空、沒有 `relations`、沒有 `%kind`、鍵全是數字）的最大數字鍵 + 1，空的 `0`，其餘照舊落空；`%kind`——依序 `%morphism`／規則 ⟹ `#logic`，型別值／使用者欄位結構型別（與 `%super` 用同一組判斷，含淺層強制）⟹ `#type`，`%val` ⟹ `#data`，`relations` 非空或「每個成員在自己拼法的鍵下帶 rank 的標籤」⟹ `#enum`，元組形 ⟹ `#tuple`，其餘 `#combo`。
        *   什麼都不寫進值裡：根不動。
    *   **驗收關**（`acc/q160/gate.sh`，紀錄 `gate.out`；`cargo` 工作串行，之後五條單執行緒量測流並行）：
        *   本探針 **4／4** 兩次；
        *   全樹（含本探針，在 `e5e57e7` 上）**352 個目標（349 個 `Running`、3 個 `Doc-tests`）、3119 通過、1 失敗**——失敗的就是 §4 那個釘（`cc.%kind` 讀 `#combo`）；`b90e78b` 改釘後該檔 17／17，全樹算起來 3120 通過、0 失敗。三支成本探針 38.33s、30.00s、31.49s；
        *   conformance **213／213**（空目錄前後 0）；身分紅線與 v0.159.0 逐行相同；IO 鏈 N=2000 的根 `577a47a8feb1021a`；
        *   交叉編譯 0 error；編譯警告 21 條，與 v0.159.0 同一組。
    *   **整套盤點**（`acc/inv159/cand159.py`，參考與 v0.159.0 標籤建置**同時跑**，`acc/q160/cand_ref.txt`、`cand_159.txt`）：各 719 行；`mcmp.py` **0 行**；`tcmp.py` **0 行**。讀數只差版本字、四千長引用鏈溢位訊息的行程號、`self a` 配置失敗訊息、`random` 的根，以及 `I-352` 那兩行（`%len` 讀 `3`；記錄的 `%len` 照舊 `_`）。
    *   **格子**（`acc/q160/s1.py`、`s2.py`，兩極）：與偵察逐行相同。
*   **走過的路**：
    *   第一版參考只認 `relations` 非空的 poset；存進倉再讀回來的 poset 讀成 `#combo`，加上「帶 rank 的成員」；再加「在自己拼法的鍵下」，免得把放了幾個 poset 標籤的記錄當成 poset（這條守衛找不到承重的形，見變異 mP）。
    *   第一版探針少了寫過尾巴的清單與經路徑取出的標籤（見變異表）。
    *   全樹紅了既有釘 `pin_meta_reads_stay_open`，照它註解寫的意圖改（§4）。

*   **變異**〔`acc/q160/mut.py`、`mutrun.sh`；在參考 `e5e57e7` 上，紀錄 `mut.out`、`mut2.out`、`mut_*.log`〕：

    | 變異 | 第一版探針（`e7d00e6`） | 現在的探針（`0915ad6`） |
    | :-- | :-- | :-- |
    | mL `%len` 只給清單，不給元組 | r1 2、r3 1 格 | — |
    | mB 字串的 `%len` 數位元組 | r1 3、r3 1 格 | — |
    | mC 數字鍵的個數代替最大索引 + 1 | **存活** | r1 1、r3 1 格 |
    | mK 原子不答 `%kind` | r1 1、r2 6、r3 1 格 | — |
    | mE poset 只以 `relations` 認（倉裡讀回的認不出） | r2 2 格 | — |
    | mP 拿掉「在自己拼法的鍵下」 | **存活** | **存活** |
    | mU 認不出檔案宣告的型別 | r2 2、r3 1 格 | — |
    | mO 元組形不必封閉（數字鍵的記錄成了元組） | r2 1 格 | — |
    | mS 清單字面建構時存一個 `%len` | r4 1 格（根變） | — |

    9 個擋 8。**mP 存活**：驗收方試了經路徑取出（`q: { m: _.x.#a, n: _.x.#b }`，印 `{ m: #a ;; %rank: 1 … }`）、展開、交會、管道，拿掉守衛仍讀 `#combo`，找不到讓它承重的形；原因未查（Q2）。

---

## 8. 交付回報（交付方填；本行以上一字不得動）

### 8.1 射程逐項對照

M1（r1）。複製前，工單上的引擎重編後跑本探針：r1 錯 18／22。失敗文字裡「as v0.159.0」是 0 行。十八格都是 `e0/c0`，讀數是 `_`；清單的清單與寫進檔案那兩格是 `[_, _]`。複製後單獨再跑 4 通過、0 失敗。三輪全樹裡本探針都是 4 通過、0 失敗。

M2（r2）。複製前錯 19／23。失敗文字裡「as v0.159.0」是 0 行。十九格都是 `e0/c0`、讀 `_`。複製後 r2 通過。

M3（r3）。複製前錯 11／12。十一格 `oo eval` 都讀 `_`。對照格清單的 `%kind` 沒有出現在失敗文字裡。複製後 r3 通過。

M4（r4）。複製前這 5 格就通過，根是工單寫的那五個尾巴。複製後仍是這五個：清單 `ce8e1ac3e786196c`、元組 `8ae4eacd8aac1e36`、字串 `c72cf43f22a03312`、記錄 `2c3469d2a4757c6b`、poset `c0b5f0b3bfceec1b`。

讀 `%len`、`%kind` 的地方是 `navigate_segments_unmarked`。節點沒有存這個欄位時當場算：字串的 `%len` 是 `chars().count()`（6701 行），清單或元組形的 `%len` 是最大數字鍵加 1（`derived_len`，6538 行），`%kind` 依序推斷（`derived_kind`，6559 行；Combo 上 6846 行，原子上 6697 行）。已經存了的欄位仍走原來的查找。開放記錄缺鍵仍是 `#no_coordinate`（6892 行），印出來是 `_`。

§4 那顆釘改成 Cocoon 讀 `#combo`，`%cause` 仍是 `_`。少這一行會怎樣，工單的變異表寫了：現在的探針擋下 8 個，mP 存活。這次沒有重跑變異。

oo 仍是 0.159.0，interpreter 0.2.2，parser 0.2.2。

三支成本探針三輪都綠，數字在 8.6。`cand159.py` 對這台機器上同時跑的 v0.159.0，`mcmp.py` 0 行，`tcmp.py` 0 行，見 8.6。
### 8.2 順手改動（逐項指名）

`crates/interpreter/src/lib.rs` 整段複製自 `q160-ref` 的 `e5e57e731eb9d6ee1e92d26948a9fcbe8b4c2a8d`，blob `1c60ecf20a601eb64e0b8183f8e0c7f1d343a1fd`。相對工單 `8b9b523`：79 insertions，0 deletions。

`crates/interpreter/tests/cocoon_eigenstate_probe_test.rs` 的 `pin_meta_reads_stay_open` 複製自 `b90e78bc9dc48d70183063486980736b24ea061c`，blob `df37eff57fc2b8380972048e72ad74d9ae20db69`。相對工單：3 insertions，1 deletion。§4 指定只動這一顆釘。

兩份合在一起是 2 files changed，82 insertions，1 deletion。沒有 rustfmt。探針 blob 仍是 `f3da109e9dc9b9a656c6d08dd6ddd5c8556c3c41`。規格條文沒改。版本號沒改。
### 8.3 工單哪裡是錯的

缺陷表跟這台機器上的 v0.159.0 一致：沒有存 `%len`、`%kind` 的那些形都讀 `_`。工單寫「引擎沒有在任何地方算 `%len`」是對的。補一格工單標成原因未查的：`~%List./reverse` 自己組清單，只寫索引與 `%kind`，不呼叫 `build_list_value`，所以倉裡沒有 `%len`。`build_list_value` 有寫 `%len` 的清單，v0.159.0 就讀得到——`~%List./flat_map ((x -> [x]), [1, 2])` 提交的文字是 `{ %kind: #list %len: 2 0: 1 1: 2 }`，讀 `%len` 是 `2`。

「會變的根」要收窄。字面自己算得出來、寫進檔案的讀數，根會換（`n: <<[1, 2, 3]>>.%len` 從 `5c1154f93d4763c5` 到 `55760bd313fe0e76`）。`kind: <<@User>>.%kind` 倉裡仍是那條路徑的 Thunk，根仍是 `f05e7a98ce9dab00`。見 Q4。

讀元欄位的路是這一個函式。檔案裡的路徑、`<<…>>`、`oo eval`、聯集逐支，都進 `navigate_segments_unmarked`。沒有另找到一條讀 `%len`、`%kind` 而答得不一樣的路。

這台機器上，Linux 的 `^warning:` 是 21，複製前後同一組、同一順序（去掉行號）：interpreter 18 條（`cargo fix` 13），oo 1 條，加上兩條 generated。Windows 的 `^warning:` 是 22：interpreter 19 條（`cargo fix` 14），oo 1 條。四次 `cargo check` rc 0，`^error` 0。全樹 352 個 `test result:`，349 個 `Running`，3 個 `Doc-tests`。三輪都是 3120 通過、0 失敗。
### 8.4 工單指名要你回答的問題

**Q1。** v0.159.0 的 `navigate_segments_unmarked` 只做欄位查找。開放記錄找不到 `%len`，落到 `#no_coordinate`（現在的 6892 行，複製前是同一支），印出來是 `_`。清單字面在 `eval.rs` 2698 行只插入 `%kind: #list`，不插 `%len`。提交文字是 `{ %kind: #list 0: 1 1: 2 2: 3 }`。

`list.reverse`（`builtins/list.rs` 91 行）自己組 `IndexMap`：索引、然後 `%kind`（112 行），回一個 Combo。它不呼叫 `build_list_value`（429 行）。`build_list_value` 才在 439 行寫入 `%len`。所以 `~%List./reverse ([1, 2, 3])` 的倉是 `{ %kind: #list 0: 3 1: 2 2: 1 }`，沒有 `%len` 這個欄，查找落空，讀 `_`。不是存了卻被讀丟。`flat_map` 走 `build_list_value`，v0.159.0 就讀到存進去的 `2`。

**Q2。** poset 進倉少了 `relations`。`write_combo`（`store_codec.rs` 699 行）只寫各軸的欄位，不寫關係。`#{ #a < #b }` 的物件是 `{ "#a": { ~%__nlang_atom: #a ~%__nlang_rank: 1 } "#b": { ~%__nlang_atom: #b ~%__nlang_rank: 2 } }`。多出來的是 rank 包裝：`write_atom`（631 行）把帶 rank 的標籤寫成 `__nlang_atom` 與 `__nlang_rank`，`decode_atom_wrap`（1457 行）讀回 `Atom(Tag, Pure, Some(rank))`。印出來是 `{ "#a": #a ;; %rank: 1 "#b": #b ;; %rank: 2 }`。關係本身不在字裡。

讀回來認 `#enum`，靠的是 6572 行：每個資料欄都是帶 rank 的標籤，而且鍵等於 `to_string_plain()`（`#a` 對 `#a`）。記憶體裡還沒進倉的 poset 同時有非空的 `relations`（6569 行），那一支也認。

經路徑取出再放進記錄，倉裡不是封好的標籤。`q: { m: _.x.#a, n: _.x.#b }` 的 `m`、`n` 是 Thunk，式子是 `_.x.#a`、`_.x.#b`。印 `_.q` 會把 Thunk 算出來，所以看得到 `#a ;; %rank: 1`。`derived_kind` 不強制欄位，看到的是 Thunk，`matches!(Atom(Tag, _, Some(_)))` 不成立，鍵的比較還沒走到。拿掉「在自己拼法的鍵下」，這一格仍是 `#combo`。那半段守衛在這個形上沒有承重。會承重的是「帶 rank 的標籤」那半段：倉裡的 poset 成員已經是封好的原子，鍵又剛好是自己的拼法，兩邊同時成立。

這條鍵的比較留著。參考寫了它。這台機器上量到的形，留下與拿掉讀數一樣；poset 認得出來，靠的是 rank 那半段。沒有重跑 mP。

**Q3。** 會，但只強制還是 Thunk 的欄位。`is_user_field_type_combo` 不強制，Thunk 形態的 `@str` 它看不見。接著走 `combo_embeds_type_marker_shallow`（6508 行），跟 `%super` 同一支：Thunk 最多強制 8 次，再往下看內層 Combo。`@User: { name: @str }` 的 `name` 在倉裡是 `@str` 的 Thunk；這一支把它強制成標記，`%kind` 才是 `#type`。

封好的大記錄不強制。8000 個整數欄，`_.h.%kind` 三次平均 0.1420s，讀 `_.h.k0` 是 0.1394s，v0.159.0 讀 `%kind`（落成 `_`）是 0.1466s。2000 欄是 0.0555s，讀一個欄位 0.0563s。2000 個仍是 Thunk 的欄（`k{i}: _.y`）會逐欄強制，三次平均 0.9309s，v0.159.0 的落空是 0.2980s，答案是 `#combo`。成本在 Thunk 的欄上，跟欄數一起長；封好的資料記錄與讀一個欄位同一段時間。

**Q4。** 讀數變的是工單那張表：清單、元組、字串的 `%len`，以及記錄、元組、poset、原子、混血、聯集、檔案宣告的型別的 `%kind`。照舊的仍照舊：記錄與數字沒有 `%len`，寫明的 `%len: 7` 讀 `7`，`~%List./len` 讀 `3`，清單 `%kind` 是 `#list`，箭頭 `#logic`，`@int` 是 `#type`，寫明的 `%kind` 照寫的讀。Cocoon 的 `%kind` 從 `_` 改成 `#combo`。

根不變的，是沒有把讀數寫進成員的檔案。r4 五格與 v0.159.0 同一個尾巴。另外 `q: { a: 1, b: 2 }`、`x: 5` 的根兩邊都是 `e605b17e8c29e584`。poset 帶兄弟的根兩邊都是 `c0b5f0b3bfceec1b`。`cand159.py` 去掉時間、MB、版本字與 `memory allocation of N bytes` 之後，根的差只剩 `random` 那六格，見 8.6。

根會變的，是字面讀數落地之後寫進倉的成員。v0.159.0 把 `n: <<[1, 2, 3]>>.%len` 存成 Thunk `<<[1, 2, 3]>>["%len"]`，讀 `_`，根 `5c1154f93d4763c5`。這次提交落地成 `n: 3`，根 `55760bd313fe0e76`。`kind: <<{ a: 1 }>>.%kind` 從 `14faaeddb515e4ff` 到 `dd711c1bf32ec07e`，倉裡是 `kind: #combo`。`SYNTAX_08` 那行從 `e4c5b0caefd4b99d` 到 `c80a6751dccfaed2`，倉裡是 `len: 3`。`kind: <<@User>>.%kind` 兩邊根都是 `f05e7a98ce9dab00`：倉裡仍是 Thunk `<<@User>>["%kind"]`，讀的時候才是 `#type`。

**Q5。** 三支成本探針在三輪全樹裡都通過，時間見 8.6。`cand159.py` 這次與 v0.159.0 極點同時跑，`2026-12-07 03:46:36` 起（pid 2577320、2577321）。這次檔 `04:05:41`，極點檔 `04:05:54`。兩邊 719 行、rc 0。`mcmp.py` 0 行。`tcmp.py` 0 行。`inv159/wd` 前後都是 0。
### 8.5 探針

沒有新探針。`crates/oo/tests/a_node_reads_its_length_and_kind_probe_test.rs` 沒有改，blob `f3da109e9dc9b9a656c6d08dd6ddd5c8556c3c41`。

既有釘只改了 §4 那一顆，見 8.2。

複製前（重編工單引擎，`2026-12-07 02:52:38`–`02:53:02`，其中編譯 17.35s、測試 6.31s）：r1 錯 18／22，r2 錯 19／23，r3 錯 11／12，r4 通過。日誌第一行是 `Compiling nlang-interpreter v0.2.2`。`test result: FAILED. 1 passed; 3 failed`。複製後單獨再跑 4 通過、0 失敗，6.31s（編譯 17.31s，`02:53:09`–`02:53:33`）。三輪全樹裡都是 4 通過、0 失敗：2.80s、2.81s、2.80s。
### 8.6 數字

機器 `gali-pc-26`，rustc 1.96.1（31fca3adb 2026-06-26），16 核，MemTotal 22354052 kB，SwapTotal 8388604 kB，磁碟起始 777G 空、結束 776G 空。量的是這台機器上這次交付。`ulimit -v 16000000`。

複製前的檢查：Linux `2026-12-07 02:52:33`–`02:52:37` rc 0，Windows `02:52:37`–`02:52:38` rc 0。複製後：Linux `02:53:02`–`02:53:05` rc 0，Windows `02:53:05`–`02:53:09` rc 0。去掉行號之後，兩邊的警告多重集合相同、順序相同。`^warning:` Linux 21、Windows 22。`^error` 0。

`git describe --tags --always --dirty=+` 在複製後是 `v0.159.0-1571-g8b9b523+`。二進位印 `oo v0.159.0-1571-g8b9b523`。`crates/oo/build.rs` 在複製前的乾淨樹上跑過，HEAD 沒有動，`+` 沒有編進去。

全樹 `cargo test --release --offline --workspace --no-fail-fast`：

*   第一輪 `2026-12-07 02:53:33`–`03:11:02`，rc 0。332560 bytes，raw `4ac1789ae9c5816b783c41d5ac1640c5b460c26c47c741620af282364862e510`，norm `fd840144a34b371a40563a49d3270222f6c3d53dcccb1188da09bbe30546236a`。352 個 `test result:`，349 個 `Running`，3 個 `Doc-tests`，3120 通過，0 失敗。
*   第二輪 `2026-12-07 03:11:02`–`03:27:59`，rc 0。332405 bytes，raw `712dc01422831e860df9c14cb1b8bd4925291a2cf046a010db59f8eb92846350`，norm `05a0634b87532dee6271bdf1e9a0c84b7ec9690ed28fead064d7e7010dc62a16`。3120 通過，0 失敗。
*   第三輪 `2026-12-07 03:27:59`–`03:44:41`，rc 0。332405 bytes，raw `30e262e5d018c04e229c622269f6be277f03d7871ae8e80b9c06c1302f19ad34`，norm `5c08781c0f93929d10879f95814cc8cb9d113cb88b220563fd8e70ebc77c42d0`。3120 通過，0 失敗。

`I-339` 的 `r3_a_consumed_working_set_is_not_reported_as_empty` 三輪都通過。`advert_persistence_probe_test` 的 r5 三輪都通過。`r13_an_accepted_peer_is_recorded_or_the_command_says_it_was_not` 三輪都通過。重跑沒有發生。

三支成本探針，三輪都是 0 失敗：

*   `a_coordinate_that_redoes_the_rest`：4 通過，38.47s／38.61s／38.51s。
*   `a_label_that_went_one_reader_deep`：5 通過，29.68s／30.08s／29.66s。
*   `a_name_read_before_it_was_written`：4 通過，31.89s／31.85s／31.63s。

快照 `/home/gali/tmp/q160/oo`：inode 36845161，nlink 1，size 12369696，sha256 `1288e7fd6c81345a4fa7f5e8c5d829547d284837edeadf9e261f369bc9a51e0c`。v0.159.0 極點 inode 34217125，nlink 2，size 12371216，sha256 `88546c72d9629f5c7686e701d8c074d0358fd501d78d9503d6fbe4c5765b4327`，印 `oo v0.159.0`。收尾時極點的 inode、nlink、size、sha256 仍是這些。

Conformance，空目錄 `/home/gali/tmp/q160/conf.d/plain`，`2026-12-07 03:44:41`–`03:44:51`：前 0、後 0、rc 0，213／213。

身分紅線與 v0.159.0 只差第一行的版本字。根：`x: 0` `b74d775816f6b5be6cc152577b7556f6c8fdcc63433b0e31068cc2484a94ae0f`；dependency `c96c29378c9395936ea4999db37e9b6a28291b57a47d4c016ca3cdf6833fed3b`；layout=9，encoding=11；`v: 1 + 1` `df91a8ad239ea8727c3a03a71eb4b0a787312b92306db4d8b124a73faaf40199`；`q: { a: 1 + 1 }` `a3b26d08258e009a474583ee1da1b76935aae0f11cb134ba541eecba7b185945`；`f: (x -> x + 1)` `258a1a08adfd0340cdbe103e4f4851bea107a67e298e72d6679badc0595bfd1f`；`k: { a: 1, _: 9 }` `420a0c9f4592b49ace8c8aacec690fd0a70953b1bd2158260e68c3acce710d9e`。IO 鏈 N=2000，兩邊都是 rc 0、根 `577a47a8feb1021a`（這次 `03:44:52`–`03:45:32`，v0.159.0 `03:45:32`–`03:46:12`）。

盤點 `cand159.py`：這次與 v0.159.0 同時跑，`2026-12-07 03:46:36` 起（pid 2577320、2577321）。這次檔 `04:05:41`，極點檔 `04:05:54`。兩邊 719 行、rc 0。`mcmp.py` 0 行，`tcmp.py` 0 行。`inv159/wd` 前後都是 0。兩份都是這台機器上新跑的。`mcmp.py` 與 `tcmp.py` 把極點放在前、這次放在後。

去掉時間、MB、版本字、以及 `memory allocation of N bytes` 這句之後，還差下面這些。`self a` 那格兩邊都是 `memory allocation of 112 bytes failed`，尾巴都是 `no`。

*   四千長引用鏈，兩邊 rc 134。溢位訊息裡的數字 `2585047` → `2585024`。
*   六格 `random` 的根：`8da6572b3685` → `4fd38385c12a`，`0f035a8d8393` → `945e842d40bd`，`90ffce265a3f` → `8286b3f30332`，`4693c17528f4` → `dc9bf5aa30ef`，`39b92b0218ec` → `8d12e6a55b40`，`66b1391e7bd0` → `f83571168789`。讀數都是 `#true`。
*   `I-352`：`<<_.l>>.%len`、`_.l.%len`、`<<_.s>>.%len` 從 `_` 到 `3`，`<<_.r>>.%len` 仍是 `_`，`<<_.l>>.%kind` 仍是 `#list`。`oo eval` 的 `%len` 從 `_` 到 `3`，`%kind` 仍是 `#list`。
### 8.7 你認為需要改規格之處

`SYNTAX_07` §3 的註解把 `<<user>>` 寫成 `%kind: #data`。`SPEC_05` §4 與 `SPEC_09` §6 是 `#combo`，SYNTAX 在 SPEC 之下。這次沒有改規格。收尾時改那一行註解。
## 9. 驗收（驗收方填）

### 9.1 驗收（2026-12-07，交付 `b8101e5`）：**受理**

交付的 `lib.rs` 與參考 `e5e57e7` 是同一個 blob（`1c60ecf`），`cocoon_eigenstate_probe_test.rs` 與 `b90e78b` 是同一個 blob（`df37eff`）；相對 `b90e78b`，程式碼 0 個檔不同；`8b9b523` 以來被動的釘只有 §4 那一個檔；探針 blob 仍是 `f3da109`；§8 以上一字未動。

驗收方在交付上重建（工作樹 `q157-acc` detach 到 `b8101e5`，乾淨，自己的 target；二進位印 `oo v0.159.0-1572-gb8101e5`；腳本 `acc/q160/acc.sh`，紀錄 `acc.out`；`cargo` 工作串行，之後六條單執行緒量測流並行，07:53–08:13）：
*   **本探針** 連跑 5 次，5／5 綠。
*   **全樹** rc 0：352 個 `test result:`（349 個 `Running`、3 個 `Doc-tests`），通過 3120、失敗 0；§4 那個釘的檔 17／17。三支成本探針 38.67s、29.69s、31.45s。
*   **編譯警告**：21 條，去掉行號與 v0.159.0 的標籤建置同一組；Windows 0 error。
*   **conformance** 213／213，空目錄前後都是 0；身分紅線與 v0.159.0 相同；IO 鏈 N=2000 根 `577a47a8feb1021a`。
*   **盤點** `cand159` 交付與 v0.159.0 標籤建置**同時跑**，各 719 行、rc 0；`mcmp` 0 行；`tcmp` 0 行。讀數對參考的驗收關只差版本字、四千長引用鏈溢位訊息的行程號、`self a` 配置失敗訊息、`random` 的根。
*   **格子**（`acc/q160/s1.py`、`s2.py`，兩極）：與驗收關逐行相同。
*   **四十份掃描**（`acc/acc160`，對 `acc159`）：只差 `q117/outside` 的亂數根；`wd` 留下 28 個，與 `acc159` 相同。

**變異 mP 擋下了**（工單 Q2）：交付方指出經路徑取出的成員在倉裡是 Thunk，`derived_kind` 不強制，走不到鍵的比較——驗收方對過程式碼，屬實。驗收方另找「帶 rank 的標籤直接放在不是自己拼法的鍵下」的形（`acc/q160/mp.py`、`mp2.py`，紀錄 `mp2.out`、`mp2_mP.out`）：`~P: #{ #a < #b }`、`t: (~P.#a, ~P.#b)` 的坍縮態 `_.t.%kind`，交付讀 `#tuple`，拿掉守衛（mP，`acc/q160/mpb.sh` 編出 `oo-mP`）讀 `#enum`。這一格加進 r2（tools `dev` `333f126`，探針 blob `a40c787`；`acc/q160/cell.sh`，紀錄 `cell_*.log`）：交付 4／4；mP r2 錯 1／24；v0.159.0 r2 錯 20／24（新格讀 `_`）。變異 9 個全擋。
*   順帶量到（兩極相同）：同一個元組的結構態 `<<_.t>>` 印得出 `{{ 0: #a ;; %rank: 1 1: #b ;; %rank: 2 }}`，但 `<<_.t>>.%kind`、`.%len`、`.0` 都讀 `_`；`t: (~P.#a, 1)`、`f: (x -> { m: x })` 與 `q: f 1` 的 `<<_.q>>.m` 也一樣，坍縮態照常。與 `I-359` 同一個樣子（結構態讀到沒強制的配方），寫進那一列；是不是同一個成因，原因未查。

**工單錯處**（§8.3，交付方指出，驗收方量過）：§4「根不動」說得太寬。把字面的讀數寫進成員的檔案，提交時那個讀數落地成值，根會換（`acc/q160/q4.py`，紀錄 `acc_q4.out`）：`n: <<[1, 2, 3]>>.%len` 從讀 `_` 變成讀 `3`，根 `f80ac5a8d83e20a0` → `b693b64891c14726`；`kind: <<{ a: 1 }>>.%kind` 與 `SYNTAX_07`、`SYNTAX_08` 那幾行也換。存成路徑 Thunk 的不換：`kind: <<@User>>.%kind`、`m: _.l.%len` 兩邊同根。只放形狀的檔案（r4 五格、`q: { a: 1, b: 2 }`、poset）兩邊同根。驗收方量到的雜湊與交付方的不同，因為檔案寫法不同（交付方的檔案是什麼，原因未查）；方向一致。這些讀數本來是 `_`，現在是規格要的值，根跟著換是應該的，不是缺陷。

**交付方的其他答案**：
*   Q1（`~%List./reverse` 自己組清單、不經 `build_list_value`，所以沒存 `%len`；`flat_map` 經過，v0.159.0 就讀得到 `2`）補上了偵察標「原因未查」的那格。所引的行驗收方沒有逐行看。
*   Q3（`%kind` 與 `%super` 走同一支淺層強制；封好的記錄不強制，仍是 Thunk 的欄逐欄強制，2000 個 Thunk 欄 0.93s 對 v0.159.0 落空的 0.30s）驗收方沒有另量；這筆成本是 `%super` 已經有的那一支，不是這次新開的路。
*   Q5、§8.7 同意。

**收尾要寫的**（切版時，驗收方）：
*   **修正**：`<<x>>.%len` 對清單、元組、字串答長度（清單與元組是最大索引 + 1，字串數字元）；`<<x>>.%kind` 對每一種節點都答（記錄 `#combo`、原子 `#data`、元組 `#tuple`、poset `#enum`、檔案宣告的型別 `#type`），檔案裡與 `oo eval` 一樣。Cocoon 的 `%kind` 從 `_` 改成 `#combo`。
*   **增量**：無新語法；引擎一個檔 +79，一個既有釘 +3／−1。
*   **規格**：`SYNTAX_07` §3 那行註解 `#data` → `#combo`（編輯性，照 `SPEC_05` §4、`SPEC_09` §6）。
*   **Inbox**：`I-352` 清單、元組、字串的 `%len` 與 `%kind` 關；記錄與區間的 `%len` 另開裁定列。
