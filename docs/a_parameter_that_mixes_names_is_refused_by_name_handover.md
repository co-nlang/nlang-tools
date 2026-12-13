# 混了別的東西的參數具名拒絕（Q-178）

探針：`crates/oo/tests/a_parameter_that_mixes_names_is_refused_by_name_probe_test.rs`（不得修改；`aabf3da` 加 r4 `2e4fb64`，blob `e9c1b3a`）；fixture `crates/oo/tests/fixtures/v177_mixed_parameters_repo`（`2e4fb64`，v0.177.0 標籤建置寫的倉，不得重生）。
佇列：`nlang-spec/meta/WORK_QUEUE.md` §3「2026-12-14 — 開 Q-178」；Inbox `I-384`（Q-177 交付時記下，v0.177.0 盤點加寬）。
裁定 **D140**（2026-12-13，用戶選乙，射程選「整類」）：tuple 參數 `((x, y) -> …)` 與並列的多參數 `(x y -> …)`，每個元素都要是裸名字；只要點了名又混了別的東西（型別、模式、字面、`_`、巢狀 tuple、帶前綴的路徑），在剖析時具名拒絕，訊息指出行列與本款，並給出拼法。另一條路（甲：照組合讀，`(x @int y @int -> b)` ≡ `(x @int -> y @int -> b)`、tuple 元素帶模式）未取：多一種合法拼法、以後難收；乙可反悔，以後可逐種放寬。

---

## 0. 判準

*   **人寫的文字**（檔、`oo eval`、`repl`、`fmt`、`lint`）：箭頭左手邊是 tuple 或並列，裡面有名字、又有任何不是裸名字的元素，就是剖析錯誤：`parameter mixes names with patterns at <行>:<列>: `<參數原文>` — … (SYNTAX_11 §2, D140); …`。被拒的檔整個不演化、不提交，宇宙不變。
*   **另一半不動**：只有名字（`((x, y) -> …)`、`(x y z -> …)`）；一個名字帶它的模式（`x @int`、`x @{ P }`、`x @(P)`、`_ @{ P }`，Q-174）；沒有名字的模式（`((@int, @str) -> …)`、`((_, _) -> …)`、`((1, 2) -> …)`）；每個名字一支箭頭（`x @int -> y @int -> …`）；一個名字配 tuple 模式（`p @{ (@int, _) } -> …`）；表的一列 `{ @{ (@int, _) }: ((x, y) -> …) }`——讀數與根都不動。
*   **較早引擎存下的文字照舊讀**：倉裡的 `%code`、配方是當時寫下的文字；引擎自己印出再讀回的文字（判「印不印得回去」）也一樣。這些照 v0.177.0 讀：讀數相同、根相同、之後照常寫入。

## 1. 缺陷（量 v0.177.0；`acc/q178/s1.py`，`s1_v0.177.0.out`；探針校準 `cal_pole.log`）

左手邊整個被當成一個模式求值：名字沒綁上，型別、模式也沒作用，**靜默**讀 `_`。

| 寫法 | v0.177.0 |
| :-- | :-- |
| `((x @int, y) -> x + y) (1, 2)`、`((x, y @int) -> …)`、`((x @{ 0.. }, y) -> …)` | `_` |
| `((x @int, y @int) -> 7) ("a", 2)` | `7`（`@int` 沒擋 `"a"`） |
| `(x @int y @int -> x + y) 1 2`、`(x y @int -> …)`、`(x @{ 0.. } y -> …)` | `_` |
| `((x, _) -> x) (1, 2)`、`(x _ -> x) 1 2`、`(_ y -> y) 1 2` | `_` |
| `((x, 1) -> x) (5, 1)`、`((x, #a) -> …)`、`((x, "s") -> …)`、`((x, @int) -> …)` | `_` |
| `((x, (y, z)) -> x + z) (1, (2, 3))`、`(((x, y), z) -> …)`、`((1, (y, z)) -> z)` | `_` |
| `((x, y) @{ (@int, _) } -> x) (1, 2)` | `_|_ #no_matching_branch` |
| `(x 1 -> x) 1`、`(x (y, z) -> x)`、`(/f x -> x) 1` | `_`；`/f x` 交回箭頭本身 |
| 寫在檔裡 | 照收、照存 |

*   **成因**：剖析器只把「全是裸名字」的並列摺成柯里化（`fold_multiparam`，G2-M）；直譯器只把「全是裸名字」的 tuple 包成 `%params`（G5）。兩處當年（2026-07-12）都把其他形狀明寫為「範圍外、照舊」（`tuple_destructure_probe_test.rs` 開頭：「寧漏勿誤」）。其他形狀走 `eval_pattern_morphism`，整個左手邊當模式求值，`x`、`int` 是沒綁的名字 ⟹ `_`。
*   **規格**：`SYNTAX_11` §2 #4 只寫了 `(x y -> …)` 與 `((x, y) -> …)`；`SPEC_07` §1.1.2 把它們列為「只有綁定名」的箭頭；元素帶型別、模式怎麼讀，規格沒寫——D140 裁定。規格、conformance、網站、tools 的測試與範例裡沒有人寫這些形狀（`acc/q178/corpus.py` 掃 3772 個 `->`）。

## 2. 依據；會變的與不動的

*   **依據**：D140（見開頭）；D139（同一類：文法沒定義的組合，在剖析時具名拒絕）；Q-174（`x @{ P }` 是一個名字帶模式）；Q-092 的 v0.93.0 倉 fixture 立下的慣例——較早引擎寫的倉，現在的引擎要讀得回來。
*   **會變的**：§1 每一形，人寫時改為具名拒絕（`oo eval` rc 1；檔演化 rc 1、不提交）。`oo fmt`、`oo lint` 讀到這種檔也報同一句（lint 是 `PARSE-SKIP`）。
*   **不動的**：§0 的另一半；較早引擎存下的倉（r4）；conformance；身分紅線；IO 根；所有既有探針。

## 3. 射程＝不變式（不是機制）

*   **M1 人寫的混合參數具名拒絕**（r1，38 格就地 + 7 個檔）：型別、`@{ }`、`@( )`、`_`、字面、標籤、字串、型別路徑、區間、巢狀 tuple（任一層有名字）、tuple 之後的模式（`(x, y) @T`、`(x, y) @{ P }`）、並列裡的字面或 tuple、帶前綴的路徑（`/f x`）、多段路徑（`y.z`）；寫在箭頭本體、記錄、清單、表的本體、`&` 右邊、管道後面；檔的第一行與第二行（行列）、之後的寫入（先前的提交不動）。訊息要含 `mixes names with patterns`、`SYNTAX_11`、`D140` 與行列。v0.177.0 錯 45／45。
*   **M2 另一半**（r2，30 格就地 + 9 個檔）：§0。v0.177.0 全對。
*   **M3 根**（r3，16 個檔）：被拒的檔沒有根；之後被拒的寫入，根停在前一個提交；另一半的根與 v0.177.0 相同。
*   **M4 較早引擎存下的文字照舊讀**（r4，fixture）：v0.177.0 寫的倉，存下的文字裡有 `((x, (y, z)) -> …)`、`(x _ -> …)`、`((x @int, y) -> …)`、`((x, _) -> …)`：照舊讀、寫 `z: 1`、之後往記錄寫讀者，讀數與根都和 v0.177.0 相同。
*   **這件事的每個入口**：凡是剖析 n/ 文字的地方，都要分清「人寫的」與「引擎寫的」。參考做了：檔與 `oo eval`（`parse_program`、`parse_expr_only`，拒）；倉的解碼（`store_codec.rs` `parse_body`）與 `unify.rs` 判「印不印得回去」的四處（`parse_stored_expr`，照舊）。**沒有做、要你逐一判並量的**：`universe.rs` 展開列重新落地（`parse_program(&format!("...{row}"))`）、`oodp.rs` 的線路請求與廣告、`discovery_config.rs`、`repl`、`lint`、`fmt`。**若你找到另一處引擎寫的文字仍被拒、或人寫的文字沒被拒，請在 §8.3 指名並量它。**

## 4. 紅線（今天綠，必須保持綠）

*   本探針 r2、r3 的另一半、r4；`tuple_destructure_probe_test`（G5）、Q-174、Q-175、Q-177 的探針；所有既有探針與 conformance，**不得動任何既有探針**。
*   全樹、conformance（`nlang-spec` 的 `local`，**新的空目錄裡跑**，前後印 `ls -A | wc -l`）、交叉編譯 `cargo check --release --offline -p oo -p nlang-interpreter -p nlang-parser --target x86_64-pc-windows-gnu` **0 error**；編譯警告與 v0.177.0 同一組（21 條）。
*   身分紅線（`acc/q132/r1/red127.sh`）與 v0.177.0 逐行相同；IO 鏈 N=2000 的根 `577a47a8feb1021a`。
*   **整套盤點沒有一格比 v0.177.0 慢逾 25％、大逾 25％、讀數不同**（`acc/inv177/cand177.py`，同一台機器、**兩個建置同時跑**；`I-384` 那三格改為具名拒絕是預定的改變）；三支「成本要線性」的探針綠。
*   `OO_Q170_SHADOW=1`、`=2` 下 conformance 照綠。

## 5. 必答（請在交付報告裡回答，逐題）

*   **Q1 入口**：列出每一處剖析 n/ 文字的地方（§3 最後一條），逐一說明它讀的是人寫的還是引擎寫的、現在拒不拒，並各量一格。特別是 `universe.rs` 展開列重新落地：展開帶進來的記錄若含一支混合參數的箭頭（v0.177.0 寫的倉裡），之後再演化會怎樣。
*   **Q2 第二處摺疊**：`parse_expr` 裡 `pipe_expr`／`join_expr`／…／`type_ann_expr` 那一臂也檢查 `morphism_op`。變異 mI（拿掉那裡的檢查）存活。文法裡 `morphism_op` 只出現在 `morphism_expr`——那一臂走得到嗎？走得到就量一格；走不到，留或拿掉檢查，寫明理由。
*   **Q3 舊倉讀回**：`parse_stored_expr` 讓存下的文字照舊讀（v0.177.0 的讀數，靜默 `_`）。若之後有人把這樣的值印出來（`oo eval` 印箭頭、`fmt`），印出的文字再貼回檔裡會被拒——量一格，寫在 §8.3，不必修。
*   **Q4 lint 與 fmt**：`oo lint`、`oo fmt` 讀到混合參數時說什麼；`lint` 以 `PARSE-SKIP` 帶過整個檔是否足夠（同一檔裡其他問題就不報了），量一格。
*   **Q5 讀數、根、成本**：哪些根動了（應該沒有：被拒的寫入之前沒有、之後也不存）；三支成本探針秒數；`cand177` 兩版同時跑的 `mcmp`、`tcmp`、讀數差逐列分類。

## 6. 明文不在射程內

*   **照組合讀混合參數**（甲）：D140 沒取。
*   `((x, ^y) -> …)`：今天就是文法錯誤，照舊。
*   箭頭左手邊的 `|`、`&` 裡夾名字（`(1 | x -> …)`）：不是 tuple 也不是並列，D140 沒管，照舊。
*   `I-383`（帶效應的箭頭在記錄裡）、`I-382`、`I-379`、`I-380`。

## 7. 探針完整性（沒有 `#[ignore]`：紅就是紅）

*   r1：38 格就地 + 7 個檔（45）；r2：30 格就地 + 9 個檔（39）；r3：16 顆根；r4：3 格 × 讀數與根（6）。
*   **校準**（紀錄 `acc/q178/cal_pole.log`（`q173-mut` detach 到探針提交 `2e4fb64`，即 v0.177.0 的引擎）、`cal_ref.log`（參考 `3a8c9ff`））：v0.177.0 r1 錯 45／45、r3 錯 7／16（被拒的七個檔今天照收、有根），r2、r4 綠；參考 4／4。第一輪在 `aabf3da` 上（沒有 r4）兩邊同樣是 r1 45／45、r3 7／16，r2 綠（`cal.v1.out`）。
*   第一個探針提交（`aabf3da`）沒有 r4：參考第一版只在剖析器裡拒，驗收方之後量到 v0.177.0 寫的倉只要某支箭頭的本體裡存著混合參數，整個宇宙每個座標都是 `#object_undecodable`（連 `_.n` 都讀不到）。修正提交 `2e4fb64` 加 r4 與 fixture。

## 參考實作；驗收方的量測

*   **參考實作**（tools 分支 `q178-ref`，`2e4fb64` 之上一個提交 `3a8c9ff`；`crates/parser/src/lib.rs` +99、`crates/interpreter/src/store_codec.rs` +2／−1、`unify.rs` +4／−4）：
    *   剖析器在建箭頭的地方（`morphism_expr`，以及 Q2 那一臂）檢查左手邊：`Tuple` 有名字（任一層）而不是每個元素都是裸名字；並列（`Apply` 鏈）有名字而不是每片都是裸名字——只有一個名字帶 `@{ P }`（Q-174）放行；`x @T` 的左邊不是單一名字、卻有名字（`(x, y) @int`）。三者拒，訊息帶行列與參數原文。
    *   新入口 `parse_stored_expr`：同一個剖析，但不拒（執行緒區域旗標 `STORED_TEXT`，在剖析執行緒裡設、剖析完清掉）。倉的解碼與 `unify.rs` 四處重剖析改用它。
*   **走過的路**：第一版只有剖析器那一段：§1 全拒、另一半與全樹都綠——但 v0.177.0 寫的倉整個讀不了（`acc/q178/s2.py`、`s3.py`：`s2_ref1.out`）。第二版加倉的解碼：倉讀得了，但含這種箭頭的記錄之後寫讀者被拒 `#conflict at c`（Q-177 的「印回去再讀」用的是人寫的入口；`s2_ref2.out`）。第三版加 `unify.rs`：與 v0.177.0 逐格相同（`s2_ref3.out`、`s3_ref3.out`）。
*   **驗收關**（`acc/q178/sanity2.sh`，紀錄 `sanity2.out`；參考程式碼與 `3a8c9ff` 同）：
    *   全樹 370 個目標、3190 通過、0 失敗（含本探針 4 支）；三支成本探針 19.63／13.74／13.57 秒；Windows 0；警告 21 條與 v0.177.0 同一組。
    *   conformance 213／213，`OO_Q170_SHADOW=1`、`=2` 下也是，0 次 panic（空目錄前後 0）；身分紅線與 v0.177.0 逐行相同；IO 鏈 N=2000 根 `577a47a8feb1021a`。
    *   `cand177` 與 v0.177.0 同時跑，各 987 行：`mcmp` 0 行、`tcmp` 0 行；讀數差 46 行：版本字、提交位址拼法、亂數，以及 `I-384` 的三格改為具名拒絕（`((x, y) -> x + y)` 那格照舊 `3`）。
    *   偵察格：`s1`（混合參數 32 格、另一半 26 格、檔 8 格）在參考第一版與最終版逐格相同；`s2`、`s3`（v0.177.0 寫的倉，再讀、再寫、之後寫讀者）與 v0.177.0 逐格相同。
    *   掃描 `acc/q178/corpus.py`：規格、conformance、`meta/oo`、網站原始碼、tools 的 crates、範例、docs 裡 3772 個 `->`，沒有一個是混合參數（本卡探針提交之前列出的 87 處都是 Rust 型別、註解、或 `x -> y ->` 的誤判，逐一讀過）。
*   **變異**（`acc/q178/mut.py`、`cal2.sh`；紀錄 `mut_*.log`、`cal2.out`）：

    | 變異 | 擋下的格 |
    | :-- | :-- |
    | mA tuple 不檢查 | r1 27、r3 4 |
    | mB 並列不檢查 | r1 16、r3 2 |
    | mC `_` 算名字 | r1 7、r2 1、r3 2 |
    | mD 巢狀 tuple 不往裡看 | r1 2 |
    | mE Q-174 的 `x @{ P }` 不放行 | r2 4、r3 2 |
    | mF `(x, y) @T` 不檢查 | r1 2、r3 1 |
    | mG 只有名字的 tuple 也拒 | r2 7、r3 3 |
    | mH 訊息不引 D140 | r1 45 |
    | mI 第二處摺疊不檢查 | **存活**（Q2） |
    | mJ 倉的解碼走人寫的入口 | r4 5 |
    | mK `unify.rs` 重剖析走人寫的入口 | r4 2（之後寫讀者 `#conflict at c`） |
    | mL `STORED_TEXT` 從不設 | r4 5 |

---

## 8. 交付回報（交付方填；本行以上一字不得動）

### 8.1 射程逐項對照

M1。人寫的混合參數具名拒絕。基線在 `Compiling nlang-parser` 與 `Compiling nlang-interpreter` 之後，r1 錯 45／45。抄上之後探針 4／4。`oo eval` 的 `((x @int, y) -> x + y)` 在 `1:2` 拒，訊息含 `mixes names with patterns`、`SYNTAX_11`、`D140`，引用 `` `(x @int, y)` ``。檔 `f: ((x @int, y) -> …)` 在 `1:5` 拒，演化 rc 1，不提交。第二行是 `ok: 1` 再接那支箭頭，報 `2:5`。之後再寫 `f: ((x, 1) -> x)` 仍拒，根尾停在 `653102f987f6c3cd`。記錄裡之後的寫入仍拒，根尾停在 `da243c14d2c2e759`。

M2。另一半照舊。`((x, y) -> x + y) (1, 2)` 讀 `3`。`(x @int -> y @int -> x + y) 1 2` 讀 `3`。`(p @{ (@int, _) } -> p.0 + p.1) (1, 2)` 讀 `3`。表的一列讀 `3`。r2 在基線就是綠的。九個檔的根尾在 Q5。

M3。被拒的檔沒有根。r3 基線錯 7／16，那七個檔當時照收、有根。抄上之後那七個沒有根。另一半的九顆根與探針要的相同。

M4。v0.177.0 寫的倉照舊讀。沒有再寫時根尾 `90f6fae4498299af`，讀數 `5 ; _ ; _|_ #conflict ; _ ; 2`。`z: 1` 是 `e0/c0`，根尾 `81f97d083c4885cf`，讀 `5 ; 2 ; 1`。`c: { d: c.b + 1 }` 是 `e0/c0`，根尾 `0ff1f9937ef9fbd7`，讀 `3 ; 2`。s3 極點與這份逐行相同，含這三顆根。

### 8.2 順手改動（逐項指名）

只從 `3a8c9ff` 抄了三個檔。blob 與參考相同。

*   `crates/parser/src/lib.rs` `abb349d83965770816d31185dc1e1637f14ad54f`（訂單原本 `bb3ad3954026255519238e8700edd117d2bc1ebb`），numstat `99	0`。
*   `crates/interpreter/src/store_codec.rs` `7bb8b4ab94ffb40a75cf3e4f14c3722353588d7d`，numstat `2	1`。
*   `crates/interpreter/src/unify.rs` `c3aab96893cecb2584961776850e4f649311a871`（訂單原本是 Q-177 的 `78aeaa9f7a2f16ee2d3c47775851a6a55a976438`），numstat `4	4`。

短統計 `3 files changed, 105 insertions(+), 5 deletions(-)`。沒有 rustfmt。探針 blob 仍是 `e9c1b3a172de35e98d3e2f57a9ebd4a8c733cec1`。fixture `v177_mixed_parameters_repo` 沒有重生。

人寫的文字走 `refuse_mixed_parameter`。tuple 或並列裡有名字、又不是每個元素都是裸名字，就拒。一個名字帶 `@{ P }` 放行。`parse_stored_expr` 在剖析那一條執行緒把 `STORED_TEXT` 設上，剖析完清掉。倉的 `parse_body` 與 `unify.rs` 四處（`arrow_as_written`、`syntax_of`、印回比雜湊的兩臂）改走它。`parse_expr_only` 與 `parse_program` 不設這個旗標。

### 8.3 工單哪裡是錯的

工單 §1 的表與這台機器的極點相符。`((x @int, y @int) -> 7) ("a", 2)` 讀 `7`。`((x, y) @{ (@int, _) } -> x) (1, 2)` 讀 `_|_ #no_matching_branch`。`(/f x -> x) 1` 交回箭頭。寫在檔裡照收。基線 r1 45／45、r3 7／16，r2 與 r4 綠。

行列是參數原文的起點。`oo eval` 的 `((x @int, y) -> …)` 報 `1:2`。檔的第一行報 `1:5`。第二行報 `2:5`。記錄欄位裡的 `((x, (y, z)) -> …)` 報 `1:16`。箭頭本體裡再嵌一支，`oo eval` 報 `1:8`。

`((x, ^y) -> x) (1, 2)` 兩版都是文法錯誤，`1:6`，`expected unary_expr`。`oo eval` 直接吃 `f: ((x @int, y) -> x + y)` 兩版都在 `1:2` 停在文法（`expected EOI`），因為這不是一支運算式。同一個文字放進檔，走 `parse_program`，這份才用具名拒絕。

### 8.4 工單指名要你回答的問題

Q1。各入口讀的是哪一種文字、拒不拒，各量一格。

*   `parse_expr_only`（`oo eval`）讀人寫的。`((x @int, y) -> x + y)` 拒在 `1:2`。`((x, y) -> x + y) (1, 2)` 讀 `3`。`(x @int -> y @int -> x + y) 1 2` 讀 `3`。
*   `parse_program`。`oo evolve`、`oo run` 說 `Parse Error in "f.n":`，`1:5`，rc 1。`oo test` 說 `FAIL: "f.n" (Parse error: …)`，0 通過、1 失敗。`oo fmt` 說 `Parse Error:`，`1:5`。只有名字的檔印回 `k: (x, y) -> x + y`。`oo repl` 吃 `k: ((x @int, y) -> x + y)` 印 `Parse Error:`，`1:5`，行程 rc 0。`discovery.n` 寫 `affiliation_roots: []` 再接那支箭頭，`oo node trust list` 說 `parse error`，`2:5`，rc 1。空的 `affiliation_roots: []` rc 0。
*   `oo lint` 先 `parse_program`。見 Q4。剖析失敗就 `PARSE-SKIP`，到不了靜態分析。
*   倉的解碼（`store_codec.rs` `parse_body` → `parse_stored_expr`）讀引擎寫下的文字，不拒。fixture 的 `_.f`、`_.g`、`_.n` 兩版相同。`_.n` 讀 `5`。`(_.g 1) (1, (2, 3))` 讀 `_`。
*   `unify.rs` 四處重剖析也走 `parse_stored_expr`。fixture 上再寫 `c: { d: c.b + 1 }`，兩版都 `e0/c0`，根尾 `0ff1f9937ef9fbd7`，`_.c.d` 讀 `3`。沒有 `#conflict at c`。
*   `universe.rs` 展開列重新落地（約 3039 行）對每一列做 `parse_program(&format!("...{row}"))`，剖析失敗就 `continue`。列上存的是展開名字的路徑，不是記錄本體。fixture 展開 `...c`，兩版都 `e0/c0`，根尾 `8e9d71e2458a55bd`，`b` 讀 `2`、`f` 讀 `_`；再寫 `z: 1`，根尾 `4551930532a28176`，`z` 讀 `1`、`n` 讀 `5`。極點先寫下 `s: { b: 2, f: ((x @int, y) -> x + y) }`，這份再展開 `...s`，`e0/c0`，根尾 `6fdf8d7f7df58645`，`b` 讀 `2`、`f` 讀 `_`；再寫 `z: 1`，根尾 `05a88030f6e37888`。人寫的字面 `...{ b: 2, f: ((x @int, y) -> x + y) }` 拒在 `1:16`。極點先把這個字面提交（根尾 `77b57c7860b682a8`），這份再寫 `z: 1`，根尾 `2cbc1bcf4b9f989d`，`b` 讀 `2`、`z` 讀 `1`、`f` 讀 `_`。
*   `oodp.rs` 的 `parse_request`：以 `{` 開頭的一行走 `parse_expr_only`。混合參數的剖析錯誤若不是巢狀、宿主或內部錯誤，就被吞掉，落到 `unrecognized OODP request: { %op: #fetch, %hash: ((x @int, y) -> x + y) }`。這句錯誤裡沒有 D140 那句。同一段文字直接 `parse_expr_only`，D140 那句在，行列 `1:2`。`{ %op: #fetch, %hash: "abc" }` 仍剖析成 `Fetch`。`verified_operator_of_ad_source`（約 638 行）是 `parse_expr_only(ad_src).ok()?`，廣告源剖析失敗就變成 `None`，具名那句留不下來。沒有一條命令把任意一行送進 `parse_request`。JSON 請求不剖析 n/ 的箭頭。

Q2。第二處摺疊走不到。`n.pest` 裡 `morphism_op` 只出現在 `morphism_expr`（`->` 只寫在那一層）。共用的那一臂是 `pipe_expr`、`join_expr`、`cmp_expr`、`meet_expr`、`add_expr`、`mul_expr`、`infix_expr`、`type_ann_expr`，運算子不是 `->`。拿掉那裡的檢查不改變讀數。變異 mI 存活，這次沒有重跑。檢查留著，三個檔的 blob 才與 `3a8c9ff` 相同，剖析器是 `abb349d83965770816d31185dc1e1637f14ad54f`。

Q3。`oo eval '_.g'` 印出的 `%code` 是 `(x, (y, z)) -> x + z`。把印出的整段貼成 `k: <那段文字>`，`oo evolve` 與 `oo fmt` 都在 `7:14` 拒，引用 `` `(x, (y, z))` ``。倉裡的呼叫仍讀 `_`，極點與這份相同。沒有修。

Q4。`oo fmt` 對混合參數說 `Parse Error:`，`1:5`，句子與 `oo eval` 相同，`Error` 的大小寫是 fmt 自己的。`oo lint` 對「混合參數再加上 `m: missing`」只報一行 `PARSE-SKIP: parse error: …`，診斷 1 個 error、0 個 warn，沒有 R4。同一個檔只有 `m: missing` 時報 `WARN R4` use-without-def。整檔 `PARSE-SKIP` 之後，檔裡的另一個問題不報。

Q5。被拒的寫入沒有新根。停住的根尾是 `653102f987f6c3cd` 與 `da243c14d2c2e759`。另一半的檔根尾：名字組成的 tuple `032cf9ac063584a5`，並列 `e636016fc4567c45`，每個名字一支箭頭 `3e69878e0d9e15e0`，一個名字配 tuple 模式 `a595c5c0f1698760`，表的一列 `19d1e6cc9fad4af1`，`x @{ 4.. }` 與 `x @(1 | 2)` `1a6d4c005cda670c`，沒有名字的模式 tuple `4c9126f4d08ba5e7`，配方 `ddb49d74b4dce3f2`，記錄裡的有型別箭頭再寫讀者 `2f31cddd68367558`。r4 三顆根尾 `90f6fae4498299af`、`81f97d083c4885cf`、`0ff1f9937ef9fbd7`。

新鮮倉先由極點提交 `g: (a -> ((x, (y, z)) -> x + z))`，呼叫 `(_.g 1) (1, (2, 3))` 讀 `_`，兩版相同。再寫 `z: 1`，不論哪一版提交，根尾都是 `640ac2b5b66363de`，呼叫改讀 `_|_ #no_matching_branch`，兩版相同。這是 v0.177.0 在多一次提交之後自己的讀數。

三支成本探針在同一棵全樹裡：重做其餘 `a_coordinate_that_redoes_the_rest_probe_test` 19.85 秒（4 通過）、標籤深一層 `a_label_that_went_one_reader_deep_probe_test` 13.79 秒（5 通過）、名字在寫出之前 `a_name_read_before_it_was_written_probe_test` 13.61 秒（4 通過）。

`cand177` 兩個建置同時跑，各 987 行，兩邊 rc 0。視窗 00:43:20–00:56:40。工作目錄前後都是 0。`mcmp` 0 行。`tcmp` 0 行。沒有一格記憶體大過 25％，也沒有一格慢過 25％。

原始相差 223 行。去掉時間、記憶體、版本字、十六進位摘要與五位以上的數字之後剩 10 行。其中 7 行是提交位址的拼法（列 814、815、816、817、818、821、822）。`_.k` 的讀數兩邊相同：`7`、`7`、`_|_ ;; %cause: #conflict`、`"x"`、`6`、`_`、一層層的記錄（91 個字）。另外 3 行是 I-384（列 984、985、986）：`((x @int, y) -> x + y) (1, 2)`、`((x @int, y @int) -> x + y) (1, 2)`、`((x @{ 0.. }, y) -> x + y) (1, 2)`。極點讀 `_`，這份用具名拒絕，行列 `1:2`。`((x, y) -> x + y) (1, 2)` 兩邊都讀 `3`。

### 8.5 探針

沒有新探針。`a_parameter_that_mixes_names_is_refused_by_name_probe_test.rs` 沒有改，blob `e9c1b3a172de35e98d3e2f57a9ebd4a8c733cec1`。沒有 `#[ignore]`。

### 8.6 數字

機器 `gali-pc-26`，rustc 1.96.1（31fca3adb 2026-06-26），16 核，MemTotal 22354052 kB，SwapTotal 8388604 kB，2026-12-14。磁碟開始 750G 空著，結束 749G 空著。

訂單 `a729583ec965cacfdc95312c6324598961f4e376`，父提交 `2e4fb64f1f652dcc3e8a3af727ee834be5a67a27`。參考 `3a8c9ff62e093e9ac4694c498293256650f63888`，父提交也是 `2e4fb64`。抄之前乾淨訂單的 `git describe` 是 `v0.177.0-1690-ga729583`。`cargo build -p oo` 在還是乾淨訂單時印 `oo v0.177.0-1690-ga729583`，沒有 `+`。量測用的快照是這支，`/home/gali/tmp/q178/oo`，inode 36849781，nlink 1，12355192 位元組，mtime 2026-12-14 00:25:58.130746183 +0800，sha256 `d7d7f834eba5be5dcffe0f0f4036e29d545f97953124f6069f4c5d02cea0618b`。提交前再看一次，仍印這一行，沒有 `+`。極點 `/home/gali/nlang-baselines/v0.177.0-verify/target/release/oo` inode 34899232，nlink 2，12356184 位元組，sha256 `6c3a24a308e4fbecd85332310e7ab11094f7af2ee3651d035e97ff9b4fa2acbb`，mtime 2026-12-13 20:29:13.541880372 +0800，印 `oo v0.177.0`。cand 結束後再對過，仍是這組。`q157-acc` 仍是 `3a8c9ff`，工作樹是空的。沒有在那兩個目錄裡建置。

Linux `cargo check` 警告 21／21，Windows 22／22，錯誤 0，multiset 相同，順序相同。Linux 摘要 interpreter 18（`cargo fix` 13）加 oo 1。Windows interpreter 19（`cargo fix` 14）加 oo 1。正規化後 linux 41／41，windows 43／43。工單的「21」是 Linux 的 `warning:` 條數。檢查在 00:24:53 與 00:38:26–00:38:35。

基線探針 rc 101，1.65 秒，00:25:18 起。紀錄裡有 `Compiling nlang-parser` 與 `Compiling nlang-interpreter`。錯的是 r1、r3：45／45、7／16。r2、r4 過。抄上之後 rc 0，4 通過，1.67 秒，00:25:58 起。同一棵樹裡這支探針 1.68 秒。

全樹 rc 0，00:26:00–00:38:26，340965 位元組，8070 行，370 個 `test result:`，367 個 Running，3 個 Doc-tests，3190 通過，0 失敗。比上一張的 3186／369 多的是這支探針（4 項、1 個結果行）。`tuple_destructure_probe_test` 15 通過。Q-174 的探針 4 通過，1.45 秒。Q-175 的探針 3 通過，1.47 秒。Q-177 的探針 6 通過，23.30 秒。沒有第二輪。沒有計時比的失敗。

conformance 在新的空目錄。plain、`OO_Q170_SHADOW=1`、`=2` 都是 rc 0，前後 0 個檔，213／213，沒有 `Q-170 shadow`。視窗 00:38:35–00:38:51。

身分紅線除了第一行的版本字，其餘逐行相同。根那行都是 `x: 0 => b74d775816f6b5be6cc152577b7556f6c8fdcc63433b0e31068cc2484a94ae0f`，dependency `c96c29378c9395936ea4999db37e9b6a28291b57a47d4c016ca3cdf6833fed3b`，layout=9。IO 先這份、再極點，都沒有設 `Q125_A`，stdin 來自 `/dev/null`，都是 `N=2000 rc=0 root=577a47a8feb1021a`。鏈上另一次兩版同時設了 `Q125_A=alpha`，兩邊都是 `040999fd7495cf26`。程式讀的是這個環境變數，所以根會跟著變，兩版仍相同。

`cand177` 同時跑，工作目錄 `/home/gali/tmp/q178/cand-pole` 與 `cand-this`，前後都是 0。00:43:20 到 00:56:40。兩邊 rc 0，987 行。`mcmp` 與 `tcmp` 在 8.4。

oo 仍是 0.177.0，interpreter 與 parser 仍是 0.2.2。沒有改規格，沒有改文法，沒有改印表機。父目錄 `/home/gali/nlang` 沒有提交。

### 8.7 你認為需要改規格之處

不改。`SYNTAX_11` §2 與 D140 已經寫了這件事：tuple 參數與並列的多參數只留裸名字，混了別的東西就在剖析時具名拒絕。存下的文字仍照 v0.177.0 讀。沒有新的 D 號。

## 9. 驗收（驗收方填）

### 9.1 驗收（2026-12-14，交付 `ec51f93`）：**受理**

交付的三個原始碼檔與參考 `3a8c9ff` 是同一組 blob（parser `abb349d`、`store_codec.rs` `7bb8b4a`、`unify.rs` `c3aab96`）；`git diff 3a8c9ff ec51f93 -- ':!docs'` 是空的。對訂單 `a729583` 的 numstat 只有這三個檔與本檔（72／0，只在 §8 各小節下加字）。探針 blob 仍是 `e9c1b3a`，fixture 沒有重生，`crates/oo/tests` 從訂單起沒有一個檔改過。

驗收方在交付上重建。工作樹 `q157-acc` detach 到 `ec51f93`，乾淨，用自己的 target。腳本 `acc/q178/acc.sh`，紀錄 `acc.out`，02:15–02:28。
*   **本探針** 4／4（4.52s）。
*   **全樹** 370 個 `test result:`，3190 通過、0 失敗。三支成本探針 19.51s、13.75s、13.51s（開卡時參考 19.63s、13.74s、13.57s）。
*   **編譯警告** 21 條，去掉行號後與 v0.177.0 的標籤建置是同一組；Windows 0 error。
*   **conformance** 213／213；`OO_Q170_SHADOW=1`、`=2` 下也是，0 次 `Q-170 shadow`。空目錄前後都是 0。
*   **紅線與 IO**：身分紅線與 v0.177.0 相同；IO 鏈 N=2000 根 `577a47a8feb1021a`。
*   **格子**：`s1`、`s2`、`s3` 與參考逐格相同（各 0 行差）。`cand177` 沒有重跑：原始碼與參考相同，參考在開卡時已與 v0.177.0 同時跑過（`mcmp` 0、`tcmp` 0）。

**探針外另量**（交付與參考同形，兩邊同漏的檢查）：
*   **剖析入口逐一分類**（讀碼，`git grep` 全部 `parse_expr_only`／`parse_program`／`parse_stored_expr` 呼叫）：會重剖引擎寫下的文字的只有倉的解碼與 `unify.rs` 四處，都走 `parse_stored_expr`。`universe.rs` 展開列剖析的是路徑。OODP 的 `%ad` 在求值前過 `ensure_literal_body`（只收字面，沒有箭頭），`identify_caid` 只對廣告本體。其餘是人寫的文字（檔、`eval`、`discovery.n`、`lint`、靜態分析）。沒有漏改的入口。
*   **印出再貼回**（`x1.py` B，紀錄 `x1_acc.out`）：12 種仍合法的箭頭（名字組成的 tuple、每個名字一支箭頭、並列、一個名字配 tuple 模式、表的一列、`x @{ 4.. }`、`x @(1 | 2)`、巢狀箭頭裡的 tuple、沒有名字的模式 tuple、繭裡讀兄弟），經 `oo eval` 印、`oo fmt` 印、提交後讀倉印，三種印出貼回成新檔都 `e0c0`。新引擎不會印出 D140 拒的文字。
*   **交付方 Q3、Q5 重量**（`x1.py` A）：v0.177.0 寫 `g: (a -> ((x, (y, z)) -> x + z))`，兩版讀 `_.g` 相同、呼叫讀 `_`；印出的 `_.g` 貼回成檔，本版在 `7:14` 具名拒絕。任一版再寫 `z: 1`，同根 `0c8f642173186ddc`，兩版呼叫都改讀 `#no_matching_branch`。
*   **這個漂移只在舊文字上**（`x2.py`，紀錄 `x2_acc.out`）：8 種仍合法的形狀，提交後讀、再寫 `z: 1` 後讀，逐格相同；v0.177.0 上只有混合參數那一格漂移。舊倉裡混合參數的箭頭兩個讀數都不是值，本版不再能寫出這種箭頭，不開列。
*   順帶：`((x, y) -> …) 1`（tuple 參數收到非 tuple）讀 `#conflict`，其他模式不合讀 `#no_matching_branch`。兩版相同，原因未查，與本卡無關，不開列。

**交付方的答案**：
*   §8.2：只抄三個檔，blob 與 numstat 列出，同意。
*   §8.3：行列是參數原文的起點，與探針一致；`((x, ^y) -> …)` 兩版都是文法錯誤，在射程外，同意。
*   Q1：入口逐一量過，與驗收方讀碼的分類一致。OODP `parse_request` 把具名拒絕吞成 `unrecognized OODP request`：沒有一條命令會把任意一行送進去，請求也不帶箭頭，記下，不修。
*   Q2：第二處摺疊走不到，檢查留著，blob 才與參考相同。同意；mI 存活的理由就是這個。
*   Q3：舊倉的值印出再貼回會被拒，是 D140 的直接後果（那段文字現在不是人能寫的），驗收方重量相同。不修。
*   Q4：`fmt` 與 `eval` 同一句；`lint` 整檔 `PARSE-SKIP`，同一檔的其他問題不報——與任何剖析錯誤相同，不是本卡新增的行為。同意。
*   Q5：根尾與成本列出，同意。
*   §8.5：沒有新探針，同意。§8.7：規格收尾由驗收方在切版時做（D140 寫進 `SYNTAX_11` §2 #4、`SPEC_07` §1.1.2 與 `STATUS`）。

**收尾要寫的**（切版時，驗收方）：
*   **破壞性**：tuple 參數與並列的多參數，點了名又混了型別、模式、字面、`_`、巢狀 tuple、帶前綴的路徑，原本靜默讀 `_`（或讀錯），現在在剖析時具名拒絕，訊息帶行列、引用參數原文、給出拼法。
*   **不動的**：較早引擎寫的倉照舊讀、照舊再寫（`v177_mixed_parameters_repo`）；只有裸名字的 tuple 與並列；一個名字配模式；表的一列；conformance；身分紅線；IO 根；`oo eval` 印箭頭的方式。
*   **規格**：D140 寫進 `STATUS`；`SYNTAX_11` §2 #4 與 `SPEC_07` §1.1.2 寫明每個元素都是裸名字、混了別的東西是剖析錯誤，以及兩種正確拼法。
*   `I-384` 切版時關。
