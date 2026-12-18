# 一個提交的欄位只有一種存法（Q-185）

探針：`crates/oo/tests/a_committed_field_has_one_stored_form_probe_test.rs`（不得修改；tools `dev` `7f1ab85`，blob `44dac02`）。同一個提交改了 85 個舊探針檔（§2「會變的」，每處行尾 `AMENDED 2026-12-18 for Q-185 (…)`，改釘的註明舊值）。
佇列：`nlang-spec/meta/WORK_QUEUE.md` §3「2026-12-18 — 開 Q-185」。評估頁 `nlang-spec/meta/oo/store_form.md`（Q-184 結構評估：§1 提議、§6 八條裁定、§7 原型 P1～P3 的量測）。
**有新裁定**：store_form §6 第 4～8 條（2026-12-17、12-18）。規格要改的句子列在 §2，驗收時由驗收方改；交付方在 §8.7 指出還有哪裡要改。
**量尺**：`nlang-spec/scripts/model/oracle0.py`（模型頁 `meta/oo/one_page_model.md`）。

---

## 0. 判準

*   **任何分組同讀數、同根**：同一份寫入，寫成一個檔、各自演化再提交一次、每筆都提交、中間夾 pin，每一步 rc 0，讀數、效應做的位元組數、根都相同。Q-184 本題在內（v0.183.0 一種分組被拒 `#conflict at c`、另一種效應欄位讀 `_`）。
*   **之後才寫的名字不留過期的標籤**（2026-12-18 用戶裁甲）：讀者、函式先提交，它（直接或隔幾層）讀到的名字之後才寫，存下的與寫成一個檔相同；存下的標籤不是提交當時的預測。
*   **讀者是程式碼**（第 5 條）：讀別的欄位的欄位照寫下保留，讀到效應答案也一樣；效應答案只屬於寫下效應的那一格。記錄在列表裡、讀者讀的是另一個讀者，都一樣。
*   **讀欄位帶的是那個欄位自己的效應**（第 6 條）：沿路徑讀 `c.b`，讀值帶 `b` 自己的效應，加上沿途強制一步實際做了的；路過的開放記錄不加它的標籤；繭照 SPEC_08 §4.2.1 屏蔽。記錄自己的 `.%effect` 不變。
*   **展開一個記錄字面與直接寫進外層是兩個寫法**（第 7 條）：展開來的字面有自己的詞法作用域，兩者存成兩條根不是分組差。
*   **存法是編碼 12，照編碼紀元的慣例**（第 8 條）：新倉宣告 12；宣告不到 12 的倉照舊讀，寫入點名拒絕並指出 `oo migrate --grant migrate`（只在 migrate 推得到 12 時點名）；migrate 把 4 以上推進到 12；之前的引擎照既有規則拒 12。
*   **效應的身分不動**：一次觀測裡一個寫下的欄位做一次效應、兩次施用是兩次（Q-126 第 2、3 條）；效應做的次數與位元組數一格都不能變。

## 1. 缺陷（量 v0.183.0：本探針校準 `acc/q184/probe_cal183_*.log`；量尺 `acc/q184/o_all_v183real.jsonl`）

| 寫法 | 寫成一個檔 | 另一種分組（v0.183.0） |
| :-- | :-- | :-- |
| `c: { d: b + 1 }` 與效應欄位 `c: { w: ~%Io./append_file … }` 先提交，之後寫 `c: { b: 2 }`（Q-184 本題） | `_.c.d` 讀 `3`，1 位元組 | 第二筆被拒 `#conflict at c`，`_.c.d` 讀 `_` |
| `c: { b: 2 }` 提交，再一個檔寫 `{ d: b + 1 }`、`{ g: … }`、`{ w: ~%Io./append_file … }`（Q-184 本題） | `w` 讀 `#true ;; %effect: #io`，1 位元組 | `w` 讀 `_`，0 位元組 |
| 記錄裡讀環境的兄弟先提交、pin 成純的，再寫讀者 `c: { d: c.b + 1 }` | `3 ; 1` | 讀者那筆被拒，`_.c.f 1` 讀未施用的內建 |
| 根上的箭頭 `ra: (y -> c.b + y)` 與帶效應的兄弟 | 根 A | 根 B（兩種分組各一） |
| pin `c.b` 之後再寫讀根名字的箭頭 | 根 A | 根 B |
| 純欄位 `_.c.b`、`_.c.d`、`{ x: _.c }.x.b`、`_.ra 1`（`I-403`） | 讀 `2 ;; %effect: #io`（應為 `2`） | 同 |
| 讀者先提交、它讀到的效應函式 `g` 之後才寫（根層讀者 `k: g "x"; r: k`、讀效應欄位、兩個讀者、別名再讀欄位、呼叫造的記錄、`c: [a, b]` 等 11 形） | 根 A | 根 B（存下的標籤是當時的預測；有的讀者被存成答案）；讀數相同 |
| 記錄裡有讀環境的箭頭 `f`，再寫純讀者 `c: { d: c.b + 1 }` | `_.c.%effect` 讀 `#pure`（應為 `#io`：記錄的標籤是各欄位的 join，SPEC_08 §4.2.1） | 同 |
| 宣告 11 的倉 `oo migrate` | 說「locks out no engine」（v0.119.0～v0.183.0 開 11、不開 12） | — |

**量尺**（1024 個封閉程式；`compare0.py o_all_v183real.jsonl o_all_q185ref.jsonl`）：v0.183.0 有差的程式，以最嚴重的一種計：只差根 329、位元組不同 141、被拒 124、讀丟 57、標記 27、讀到別的值 11；參考全部相同（`worse 0`）。剩下 8 個是 G′ 合併欄的拒收，量尺自己的一欄，兩版相同（§6）。

**成因**：一個已提交的欄位有六種存法（值、效應答案、帶框的語法、Q-092 的兩側配方、`e1 & e2` 的施用、存下的 ⊥），存哪一種由提交當下節點裡有什麼決定，所以隨分組不同；之後的寫入要對每一對存法定交會規則，Q-184 那一拒就落在「帶框的語法」與「效應答案」之間（store_form §0）。

## 2. 依據；會變的與不動的

*   **依據**：store_form §1（一種存法：節點存「座標 → 定義」，定義是值或程式碼加答案表）與 §6 第 1～8 條；2026-12-18 用戶裁甲（之後才寫的名字，本卡一起修）；D110、D118、D141（記錄，不預測）；Q-125 款、Q-126 第 2、3 條；SPEC_08 §4.2.1。
*   **規格要改的**（驗收時改；交付方在 §8.7 補）：
    *   SPEC_10 §2.3.1、Q-092 款「寫不回語法就拒」改成「框存不下才拒」（第 4 條）；
    *   D131「the reader keeps the answer」、Q-146 款「交會的節點裡讀效應答案的欄位存答案」改成讀者存程式碼（第 5 條）；
    *   SPEC_08 §4.2 補一句：讀欄位不是把記錄的標籤帶進結果（第 6 條）；
    *   存法的編碼 12（第 8 條；D112／D116／D126 的慣例）。
*   **會變的**：
    *   §1 每一形改為讀對、同根；
    *   **預定的根移動**：
        *   記錄欄位的框存成路徑記號（`q: { a: 1 + 1 }`，本探針 g2；舊探針裡逐顆查過的 8 顆，`raw.sh` 兩版逐字比只差這個）；
        *   讀者存成讀者（第 5 條；含列表裡記錄的讀者）；
        *   展開記錄字面另成一條根（第 7 條）；
    *   新倉宣告 `encoding=12`；宣告不到 12 的倉寫入點名拒絕。
*   **舊探針**：改了 85 個檔（§7）：
    *   根釘：寫死的雜湊依上面的移動改，註明舊值；
    *   第 5 條：讀者存程式碼的期待（`a_reader_written_later_is_taken` 第 66 列、`a_reader_that_kept_an_answer` g1 等）；
    *   第 6 條：讀數尾註從 `;; %effect: #io` 改成欄位自己的；
    *   第 7 條：`an_effect_in_a_spread_is_done_once` g1 改成兩條根；
    *   第 8 條：寫著編碼 11 的改 12；往舊倉寫入的 21 支分兩型：
        *   不變式本身是「舊倉照舊規則寫」的，改成「寫入點名拒、聲明與 HEAD 不動、migrate 之後照新規則」；
        *   舊倉只是夾具的，先 migrate。
*   **不動的**：身分紅線四顆根（`x: 0`、`v: 1 + 1`、`f: (x -> x + 1)`、`k: { a: 1, _: 9 }`，本探針 g2）；IO 根；效應做的次數與位元組數；conformance；上面以外的所有既有探針。

## 3. 射程＝不變式（不是機制）

*   **M1 任何分組同讀數、同根**（r1，22 形、126 個比對）：Q-184 本題兩形、pin 前後、兩筆寫入順序互換、讀環境的兄弟加之後的讀者、深度上限、先型別後值、呼叫的答案在型別旁、根上的箭頭在效應旁、根上的讀者、讀者的讀者、列表裡記錄的讀者、函式在效應欄位旁、展開字面加兄弟讀者、`a: [p.v % 2]`，以及「之後才寫的函式」5 形（根層讀者的讀者、讀效應欄位、函式本體讀之後才寫的名字、別名再讀欄位、記錄與它的欄位一起放進列表）。v0.183.0 錯 14／126。
*   **M2 效應次數**（r2）：呼叫造的記錄寫兩次、先寫持有者再寫函式再寫一次（平的與展開字面各跑 5 次）、兩個寫得一樣的持有者、外面的讀者、列表的元素是呼叫、兩個記錄字面、兩者混合。
*   **M3 讀欄位帶自己的效應**（r3，第 6 條）：純欄位、記錄自己的 `.%effect`、讀兄弟的欄位、記錄字面別名的三種讀法、lens 讀者先提交、根上的箭頭。v0.183.0 錯 9／16。
*   **M4 展開字面的作用域**（r4，第 7 條）。
*   **M5 編碼 12**（g1，第 8 條）：新倉宣告 12；宣告 11 照讀、寫入點名拒、migrate 到 12（說出它鎖掉 v0.119.0～v0.183.0）後寫入照新規則；encoding 3（migrate 推不動）拒絕而不點名 migrate；宣告 13 開倉就拒。
*   **M6 不動的根與預定移動的一顆**（g2）。
*   **成本**（g3）：Q-183 g3 的形（200 個字面加之後的兄弟），每筆都提交不超過寫成一個檔的 4 倍 + 1 秒。
*   **這件事的每個入口**：凡是決定「一個已提交的欄位存成什麼」「讀回時怎麼認」「讀值帶什麼標籤」的地方：
    *   提交投影；
    *   成員寫入與讀回；
    *   Q-092 兩側配方那條路；
    *   Q-143、Q-092 R-2 在演化時把定義留成配方的兩條規則；
    *   pin 的提交路徑；
    *   路徑走訪與 lens 的標籤；
    *   預測標籤與讀者標籤；
    *   倉的編碼宣告、寫入的拒絕、migrate。
    *   **逐一分類**（Q1，§8.1）。

## 4. 紅線（今天綠，必須保持綠）

*   本探針 g2、g3；所有既有探針（改過的照新期待）與 conformance。**不得動任何既有探針**。
*   **效應的身分**：`a_field_read_again_is_done_once`、`a_record_written_four_times_is_done_four_times`、`an_effect_in_a_spread_is_done_once`（r1）、`a_record_written_inside_is_one_node`、`a_reader_of_one_of_two_alike`、`two_effects_written_alike_are_two` 綠。驗收方的第 12、13 步（列表字面一律豁免）把其中 6 支弄壞過（§參考）。
*   全樹、conformance（`nlang-spec` 的 `local`，**新的空目錄裡跑**，前後印 `ls -A | wc -l`）、交叉編譯 `cargo check --release --offline -p oo -p nlang-interpreter -p nlang-parser --target x86_64-pc-windows-gnu` **0 error**；編譯警告與 v0.183.0 同一組。
*   身分紅線（`acc/q132/r1/red127.sh`）與 v0.183.0 逐行相同；IO 鏈 N=2000 的根 `577a47a8feb1021a`。
*   **整套盤點沒有一格比 v0.183.0 慢逾 25％、大逾 25％、讀數不同**（`acc/inv181/cand181.py`，同一台機器、**兩個建置同時跑**；例外：列 864／866／867 的記憶體不超過 1.4 倍，見「參考」末）；效應做的位元組數一格都不能變；三支「成本要線性」的探針綠。讀數不同的列逐列歸到 §2「會變的」。
*   **量尺**：`oracle0.py --engine <你的建置> --work <空目錄> --max-atoms 4 --jobs 12 --closed-only`，再 `compare0.py <v0.183.0 的紀錄> <你的紀錄>`：**沒有一個程式比 v0.183.0 差**（`worse 0`）。v0.183.0 的紀錄在 `acc/q184/o_all_v183real.jsonl`（真 v0.183.0 二進位量的）。
*   `OO_Q170_SHADOW=1`、`=2` 下 conformance 照綠。

## 5. 必答（請在交付報告裡回答，逐題）

*   **Q1 每個入口的分類**：§3「每個入口」列的地方，各自存什麼、讀回時怎麼認、標籤怎麼算；沒改的說明為什麼不必。表列在 §8.1。
*   **Q2a 之後才寫的名字**：一個值先提交、它讀到的名字之後才寫，提交時怎麼讓它存下的與寫成一個檔相同（標籤、存法）。驗收方在提交投影之前對合併後的根只增地補標籤（投影依標籤選存法）；投影之後再補、`path_reader_label` 走到配方時取預測、走過別名與配方，三個變異都量不出差而收回。說明你的做法為什麼不會讓效應多做或少做。
*   **Q2 為什麼列表只豁免記錄字面**：Q-143 與 Q-092 R-2 在演化時把定義留成配方。記錄字面豁免，元素全是記錄字面的列表也豁免，元素有呼叫的列表不豁免。讀碼說明：
    *   一律豁免時，效應為什麼沒做（驗收方第 12、13 步）；
    *   提交時把列表建出來、逐元素投影，為什麼讀錯（驗收方第 11 步）。
*   **Q3 舊倉**：列出每一處寫入的入口（成員、值、根、pin、refine、gc 的寫入），說明各自在寫之前拒了沒有；encoding 3 的倉為什麼不點名 migrate。
*   **Q4 與 v0.183.0 不同、不在 §1 的**：驗收方量到一處，交付要說明是不是同一個原因：
    *   v0.93 倉（`v093_dotted_functions_repo`）migrate 之後寫 `r: c`；
    *   v0.183.0 照舊在 r 拒（R2-M3），參考照新倉的方式收下，讀數與新倉相同（`acc/q184/r18c.sh`）；
    *   驗收方原因未查。
*   **Q5 讀數、根、成本、量尺**：
    *   哪些根動了（§2 以外應該沒有）；
    *   三支成本探針與本探針 g3 的秒數；
    *   `cand181` 兩版同時跑的 `mcmp`、`tcmp`、讀數差逐列分類；
    *   量尺 `classify0.py` 的計數與 `compare0.py` 的結果。

## 6. 明文不在射程內（Inbox）

*   **`I-404` lens 讀者**：`k: { x: c }.x.b` 寫成一個檔存答案、分開提交存配方；讀數相同，根不同。v0.183.0 同。
*   **變異 mA 存活**：第 6 條在 `navigate_in_place` 那一半（路過開放記錄不加標籤），六種讀法量不出差。交付可以照參考做，也可以不做；做或不做都在 Q1 說明。
*   **量尺 G′ 合併欄的 8 個拒收**：量尺自己的一欄（把幾組寫入合成一個檔的模型拒），不是引擎兩種分組的差；P2f4 起不動，原因未查。
*   **encoding 3 的倉只讀**：v0.26.0 之前的倉（根規則 O63），migrate 推不動，第 8 條之後寫不進去。要讓它可寫是另一張卡（重定址遷移）。

## 7. 探針完整性（沒有 `#[ignore]`：紅就是紅）

*   r1 22 形（126 個比對）；r2 9 形（兩形各跑 5 次）；r3 16；r4 3；g1 8；g2 5 顆根；g3 1。
*   **校準**（`acc/q184/probe_cal183_final.log`，同一份測試對 v0.183.0 的原始碼，worktree `nlang-baselines/q185-cal183`）：參考 7／7；v0.183.0 r1 錯 14／126、r3 錯 9／16、g1 錯 4／8、g2 錯 1／5（預定移動那一顆），r2、r4、g3 綠。
    *   r2 在 v0.183.0 綠：它守的是效應次數，驗收方的中間步驟弄壞過；
    *   r4 在 v0.183.0 綠：它守的是第 7 條的作用域，P2i 弄壞過；
    *   r1 的「讀者的讀者」「列表裡記錄的讀者」兩格在 v0.183.0 綠：抓的是驗收方中途做出的分組差。
*   **改過的舊探針**（85 個檔，476 處 `AMENDED 2026-12-18 for Q-185 (…)`）：
    *   `(the store form)` 291 處（57 檔）：P2 各輪移動的雜湊釘，行尾註明舊值；逐顆由全樹驗過是參考的值，沒有逐顆再分原因（各輪的分族在 store_form §7、`acc/q184/tree_p2*.class`）；
    *   `(user 甲)` 64 處（5 檔）：之後才寫的名字，later／pinned 兩種分組落到寫成一個檔的根；
    *   `(ruling 8)` 63 處（25 檔）：編碼 11 → 12、往舊倉寫入的 29 支（點名拒或先 migrate）、鎖出名單上界 v0.183.0；新夾具 `bare3_v183_repo`（真 v0.183.0 建的裸 `3` 倉，附 README）；
    *   `(ruling 6)` 34 處（17 檔）：讀數尾註；`an_arrow_with_an_effect_in_a_record` r1 的 `_.%effect`（v0.183.0 加純讀者後讀 `#pure`）；
    *   `(ruling 5)` 11 處（6 檔）、`(ruling 4)` 3、`(ruling 7)` 2（`an_effect_in_a_spread_is_done_once` g1 改成兩條根）、`(the planned move)` 8、`(P2d)`、`(P2e)` 各 1。

## 參考實作；驗收方的量測

*   **參考實作**（tools 分支 `p2-store-form`，worktree `nlang-baselines/q157-acc`，`46be763`（tie-back v0.183.0）之上 30 個提交到 `463f490`；未推）：
    *   P2a～P2i（評估期，13 個提交，store_form §7）：框存成路徑記號、讀回時在節點裡讀；記錄字面是它各欄位的合取項；讀者是程式碼（第 4、5 條）；成員是它那次 evolve 寫下的；記錄裡的展開；讀欄位帶自己的效應（第 6 條）；成員在 fold 時標記。
    *   `ef42cc7` 編碼 12（第 8 條）：`put_value`、`put_root`、成員寫入之前 `refuse_before_store_form`；
    *   `792a5ff` 別名讀欄位帶它自己的效應；`b654058` pin 之後 Q-179 的根規則往下套（`drop_stale_labels`）；`4c1b291` 讀者的讀者在它的節點裡標記（`PROJ_NODE`）；
    *   `a689b94` → `504cea5` 演化時 Q-143 與 Q-092 R-2 豁免記錄字面，也豁免元素全是記錄字面的列表（`is_own_syntax_literal`）；
    *   `03c56dd` 只在 migrate 推得到 12 時點名它；`5b1e38f` migrate 的鎖出名單補編碼 12；
    *   `60ffd5d` 投影之前對合併後的根只增地補標籤（`gain_committed_labels`），之後才寫的名字；
    *   `463f490` 刪掉 P2h 留下的未用變數（警告與 v0.183.0 同組）。
*   **走過的路**（`acc/q184/q185_notes.md`）：
    *   p2j1 開舊倉就拒：全樹多 72 支紅，改裁第 8 條乙；
    *   p2j7 pin 後重標：量不出差，`8749a63` 收回；
    *   p2j11 提交時把列表字面建出來、逐元素投影：`l: [_.z, 2]` 讀成 `[_, 2]`、崩潰、效應次數變了，`dcd50db` 收回；
    *   p2j12／13 演化時列表字面一律豁免：`l: [f "1", f "1"]` 的效應沒做（9 支紅），`504cea5` 縮到記錄字面；
    *   p2j17（`path_reader_label` 走到配方取預測）、p2j18 投影之後再補標籤、p2j19（走過別名與配方）：有 p2j20 之後三個變異都量不出差（`mutlate.sh`），`6ae638f` 收回。
    *   P2 期間收回的見 store_form §7。
*   **驗收關**（參考 `463f490`）：
    *   全樹 381 個目標、3228 通過、0 失敗（`tree_ref185k.log`；本探針 7 支 6.85 秒）；三支成本探針 19.58／13.93／13.33 秒（Q-183 驗收時 19.67／13.78／13.65）；
    *   Windows 0 error；警告 21 條，與 v0.183.0 同一組；
    *   conformance 213／213，`OO_Q170_SHADOW=1`、`=2` 下也是，0 次 panic，空目錄前後 0；
    *   身分紅線：只差編碼 12 與 `q: { a: 1 + 1 }` 的預定移動（`a3b2…` → `e92a…`）；IO 鏈 N=2000 根 `577a47a8feb1021a`；
    *   量尺：`worse 0`（§1）；
    *   `cand181` 與 v0.183.0 同時跑，各 1112 行：`tcmp` 8 列全變快；`mcmp` 14 列，11 列變小，**3 列大逾 25％**（見下）；讀數不同 279 列（`candclass.py`：只差根 166、步驟 54、讀數 59），逐列歸得到第 4～8 條與 §1；沒有一列由收下變成拒。
*   **記憶體紅線的例外**（2026-12-18 用戶裁：接受，寫進工單）：`cand181` 列 864／866／867，`z: 7` 加 1999 個一樣的 `aI: { x: _.z }`（及 `<<_.z>>`、`z`），提交記憶體 80 → 108～111MB（+35～39％）。二分到 P2a：框以絕對路徑指名節點（`{ ~%__nlang_at: "a0" }`），2000 個相同記錄的框各不相同；v0.183.0 的框內容相同、倉裡共用一份（根物件 183KB → 287KB）。框要指名節點，之後寫進 `aI` 的兄弟才讀得到。**交付的紅線：這 3 列不超過 v0.183.0 的 1.4 倍；其餘照 25％**。
*   **變異**（`acc/q184/q185_mut.py`、`mutrun.sh`，紀錄 `mutrun_final.out`；每個變異只跑本探針）：

    | 變異 | 擋下的 |
    | :-- | :-- |
    | mB 成員 fold 前不重新標記（P2i） | r2 |
    | mC 待交會的兩側照書寫順序（P2g） | r1 |
    | mD 成員寫入不換路徑記號（P2g） | r1 |
    | mE 不拒往舊倉的寫入（第 8 條） | g1 |
    | mF 捕捉的節點只留 id（P2g） | r1 |
    | mG `frames_to_paths` 只看內容（P2g） | r1 |
    | mH 捕捉的框帶節點的整個效應（P2g） | r1 |
    | mI 走訪的終點不記（P2h） | r1 |
    | mJ 待交會的兩側照寫下（P2g） | r1 |
    | mK lens 取物件的標籤（第 6 條） | r3 |
    | mL 從 thunk 起步取它的標籤（第 6 條） | r3 |
    | mM 強制一步得到的記錄加它的標籤（第 6 條） | r3 |
    | mN 根以下不套 Q-179 的規則 | r1 |
    | mP 讀者的讀者不在節點裡標記 | r1 |
    | mQ、mR 列表字面不豁免 Q-092 R-2／Q-143 | r1 |
    | mS 列表字面一律豁免 | r2 |
    | mT encoding 3 也點名 migrate | g1 |
    | mU 鎖出名單沒有 12 | g1 |
    | mZ 投影前不補標籤（之後才寫的名字） | r1 |
    | **mA 路過開放記錄加標籤，`navigate_in_place` 那半（第 6 條）** | **存活**：六種讀法量不出差（§6） |

    收回的三步各有變異（mV、mW、mX、mY），在有 mZ 那一步之後都量不出差，所以收回（「走過的路」）。

---

## 8. 交付回報（交付方填；本行以上一字不得動）

### 8.1 射程逐項對照

引擎從參考 `463f490` 抄十個檔。下面是抄過來的程式在做的事。變異 mB–mZ 沒有重跑。mA 那一半留著，見路徑走訪。

*   **提交投影**（`project_for_commit` / `project_for_commit_at`）。交會之後、投影之前先 `gain_committed_labels`（見 Q2a）。投影依那時的標籤選存法。路徑讀者（`ExprKind::Path`、context 是 None、`path_reader_label` 有標籤）存成那個 thunk，標籤換成所讀格子存下的效應，不強制（`lib.rs` 5904–5914）。展開宇宙名字的記錄字面先建出來再投影（5916–5930），名字展開留成待展開的讀。純的、非函式、也非路徑的 thunk，若讀到交會節點裡的效應答案，Q-146 留下的那一臂仍把答案存下（6063–6071）；路徑讀者不進這臂。節點投影結束時 `frames_to_paths` 把「最後一框是這個節點」的閉包改成路徑記號：`node_id`／`merged_from`、`reads_as`、或 `part_of`；交會框、已經是路徑的框不動。記號是 `{ ~%__nlang_at: "a.b" }`（`AT_KEY`）。`PROJ_NODE` 握著正在投影的節點，讀者的讀者也在這個節點裡取標籤。讀回：`get` 經 `frames_from_paths_of`，提交落定後記憶裡的根也走 `frames_from_paths`。`frames_from_paths_here` 把記號換回欄位封上之前的那份記錄，再 `own_its_frames`。

*   **成員寫入與讀回**。`Universe::save_staged` 在寫成員之前呼叫 `refuse_before_store_form`（pin 的 evolve 也走這裡）。`injections::write` 在 `bake_met_combo` 之後 `member_frames_to_paths`：記錄由內而外，每一層用 `frames_to_paths` 把代表該記錄的框改成路徑。讀回與提交投影同一條：記號換回封框前的記錄。fold 之前，`load_staged` 在這次寫入的 context 裡 `refresh_combo_thunks`（P2i），再 `fold_over`。`fold_over` 期間 `FOLDING` 為真，兩個成員的施用走 `more_applications`，不進 `pending_meet`（`unify.rs` 893）。

*   **Q-092 兩側配方**。fold 之外，兩個帶效應、context 為 None 的 thunk 仍回 `pending_meet`（兩側各留在自己的框，觀測時強制一次）。fold 裡面改走 `more_applications`。這條路沒有改成「一律建成值」。記錄字面在交會時是各欄位的合取（P2b），欄位讀名字的留成寫下的語法，讀交會後的節點。

*   **Q-143 與 Q-092 R-2**。`is_own_syntax_literal`：`ExprKind::Combo` 為真；`List` 要每個元素都是 `Combo`。元素是施用的列表不豁免。演化時兩處用它：值裡帶著效應配方時，記錄字面與「元素全是記錄字面」的列表不退回自己的配方（`universe.rs` 1820）；這兩種也不做 `force_each_cell`（1875）。一律豁免與「提交時把列表建出來再逐元素投影」都沒有做，理由在 Q2。

*   **pin 的提交**。pin 的 evolve 是成員寫入，寫之前拒絕。pin 的 commit 走同一條提交：交會用 `pin_commit_merge`，然後 `put_root`（`put_root` 先拒絕），再 `put_commit`。`put_commit` 自己不呼叫 `refuse_before_store_form`。

*   **路徑走訪與 lens 的標籤**（第 6 條）。`navigate_in_place` 的 `passed`：繭（`closed`）帶記錄自己的效應，開放記錄帶 `Pure`。累積後 `with_effect(acc)`。`navigate_frame` 與 `bare_record_in_place` 再 `note_seen`。`bare_record_in_place` 對起點用同一條：開放記錄不加自己的標籤。記錄自己的 `.%effect` 仍是各欄位的 join（開放記錄在 `raise_thunk_effects` 裡 `effect.union(fields_effect)`；繭保留自己的）。mA（在 `navigate_in_place` 那一半把開放記錄的標籤加上去）驗收方六種讀法量不出差，留在 Inbox。這份抄本做的是「開放記錄不加」那一半。變異沒有重跑。`eval.rs` 另把 lens `obj.key` 在叫得出名字時收成路徑或字面欄位，供讀者標籤沿路徑走；`.%effect` 這一段讀的是標記本身，預測為 `Pure`。

*   **預測標籤與讀者標籤**。`path_reader_label` 只沿 context 為 None 的路徑 thunk 走，回傳終點格子存下的效應；context 為 Some、或走到 Bottom，回 None。不取預測，不走過別名與配方（那兩個變異在有 `gain_committed_labels` 之後量不出差，參考已收回）。`gain_committed_labels` 只增標籤；`drop_stale_labels` 在 `put_root` 之前只刪過期標籤。兩者都不強制。

*   **展開記錄字面與直接寫進外層**（第 7 條）。兩種寫法各有自己的詞法作用域，存成兩條根。交會把記錄字面建成它自己的記錄，名字展開留成讀；沒有把展開出來的那條根併進外層那一次寫入。

*   **編碼、拒絕、migrate**（第 8 條）。`OBJECT_ENCODING_VERSION` 與 `STORE_FORM_ENCODING` 都是 12。新倉宣告 `encoding=12`。`ensure_supported_encoding` 的可讀範圍到 12，宣告 13 開倉就拒。`encoding_after_migration`：宣告 ≥ 4 推進到 12，否則維持宣告值（編碼 3 維持 3，v0.26.0 之前的根規則）。`refuse_before_store_form`：已是 12 以上就過；migrate 推得到 12 時，寫入拒絕並點名 `oo migrate --grant migrate`；推不到時拒絕文寫「this store is read, not written」，不點名 migrate。`oo migrate` 鎖出名單在推進到 12 時把上界寫到 v0.183.0，並補「v0.119.0 through v0.183.0 open encoding=11 and do not open encoding=12」。各寫入入口拒不拒，見 Q3。

*   **沒有做的**。`I-404`：`k: { x: c }.x.b` 一個檔存答案、分開提交存配方，讀數相同、根不同，v0.183.0 也這樣，留在 Inbox。量尺 G′ 的 8 個合併拒收兩版都拒。編碼 3 的倉維持只讀，沒有做重定址。

### 8.2 順手改動（逐項指名）

只這十個檔，blob 與參考 `463f490` 相同。沒有跑 rustfmt。沒有改探針、規格、文法、夾具、`Cargo.toml`。版本維持訂單樹上的 0.183.0／0.2.2。

*   `crates/interpreter/src/bn_serial.rs` `0f77e3ef3a561375f90f0a8519e71fc69094f688`，`12	1`。待展開的名字展開以軸 10 進入身分。
*   `crates/interpreter/src/eval.rs` `a992d8bde9858ca6ab5fe01c509ac122e02a7faf`，`114	17`。開放記錄的捕捉框取欄位效應的合；lens 收成路徑；路徑框在當下節點讀；`.%effect` 讀標記。
*   `crates/interpreter/src/injections.rs` `36e5598ea0a7de4c18303ebf4adbff914feb3fb6`，`40	4`。fold 時 `FOLDING`；成員寫入換成路徑記號。
*   `crates/interpreter/src/lib.rs` `58f33e887433d894c21d00ac26911924b67269e0`，`216	12`。投影、路徑讀者、走訪的標籤、`PROJ_NODE`。
*   `crates/interpreter/src/storage.rs` `4071581160e68661f8604a5b930b166f6e3f122c`，`51	5`。編碼 12、`refuse_before_store_form`、`put_value`／`put_root` 先拒絕。
*   `crates/interpreter/src/store_codec.rs` `300cd1017b1804ac0dcdacf349c9d01d423efd62`，`18	1`。待展開列的框。
*   `crates/interpreter/src/unify.rs` `613111cfbc9d48d0cb352c56cbafdaa210cc5979`，`257	17`。記錄字面合取、fold 時 `more_applications`。
*   `crates/interpreter/src/universe.rs` `6365f6b28013dcaef4c23d10e254fbd51e872fe7`，`244	61`。`gain_committed_labels`、`drop_stale_labels`、`is_own_syntax_literal`、成員寫入前拒絕、fold 前重新標記。
*   `crates/interpreter/src/value.rs` `e79178a8427575bde6d469172b9b4852f24935bb`，`195	0`。`frames_to_paths`、`member_frames_to_paths`、`frames_from_paths`。
*   `crates/oo/src/main.rs` `983a0a40f051962fc3b0a62069b1867c9ec5f5b4`，`14	2`。migrate 鎖出上界補編碼 12。

短統計十個檔 `1161` 行增、`120` 行刪，與 `46be763..463f490` 的引擎差相同。

### 8.3 工單哪裡是錯的

工單「參考」那一節是驗收方在參考上量的。下面是這次在 `gali-pc-26`、快照 `oo v0.183.0-1728-gc4d0d6d` 上量到的、與工單不同的地方。

*   `tcmp` 9 列，都變快。工單寫 8 列。多出來的是這次印出的那 9 列，見 8.6。沒有變慢超過 25％ 的列。
*   `candclass`：只差根 166、步驟 57、讀數 59、其他 0，合計 282。工單寫步驟 54、合計 279（166+54+59）。差在步驟多 3 列。分類程式是 `acc/q184/candclass.py`，這次對這兩份 1112 行的輸出跑的。
*   全樹 `sum_tree`：`test result:` 376 行、Running 373、Doc-tests 3、通過 3228、失敗 0。工單寫 381 個目標、3228 通過。通過數相同。376 與 381 的差這次沒有再拆（一個數 `test result:` 行，一個數目標）。
*   記憶體例外三列，工單的參考是 80 → 108～111MB，紅線是不超過極點的 1.4 倍。這次同時跑：864 是 80→107（107/80 = 1.3375），867 是 80→111（111/80 = 1.3875），866 是 79→112（112/79 ≈ 1.4177）。79×1.4 = 110.6，866 超過這條紅線約 1.4MB。其餘 `mcmp` 列都變小。沒有為了這 1.4MB 再改引擎。
*   警告：Linux `warning:` 前綴 21／21，與工單的「21」相同。Windows 前綴 22／22，極點也是 22，不是新警告。工單只寫了 21。
*   三支成本探針與 g3 的秒數用這次的，見 8.6。工單的 19.58／13.93／13.33 與本探針 6.85 秒是參考那次。
*   Q4 這次量過，見 8.4。極點 migrate 之後仍在 r 拒、讀 `[1, _, 3]`；這份 migrate 之後收下、讀 `[1, 2, 3]`，與這份的新倉相同。
*   沒有修的仍在：`I-404`、G′ 的 8 個拒收、編碼 3 只讀。`compare0.py` 這次 `worse 0`。

### 8.4 工單指名要你回答的問題

Q1。八個入口的分類在 8.1。

Q2a。`gain_committed_labels`（`universe.rs` 1200）在提交交會之後、`project_for_commit` 之前（3857）。只在軸 0 與軸 5 上，經 `raise_thunk_effects`／`predict_effect` 把標籤往上加，最多 64 輪，包在 `ReadsPaused` 裡。不加強制，不跑效應。投影再依這些標籤選存法，所以先提交、之後才寫到的名字，存下的形式與寫成一個檔相同。`drop_stale_labels` 在 `put_root` 之前（3957），只刪根以下過期的標籤，也不強制。標籤只升不降的那一輪不執行程式；效應次數與做過的位元組不在這一輪裡變。投影之後再補標籤、`path_reader_label` 走到配方時改取預測、走過別名與配方，三個都是參考在有這一步之後量不出差而收回的，這次沒有重跑，也沒有加回去。

Q2。一律豁免時，列表裡的施用留成配方，演化不強制，效應沒做。驗收方第 12、13 步的例子是 `l: [f "1", f "1"]`；變異 mS 讓 r2 紅。提交時把列表建出來、逐元素投影時，`l: [_.z, 2]` 讀成 `[_, 2]`，並崩潰，效應次數也變了（第 11 步，`dcd50db` 收回）。所以只豁免記錄字面，以及元素全是記錄字面的列表。元素有施用的列表仍是配方，提交時照舊強制。

Q3。寫入前有沒有拒：

*   成員（含 pin 的 evolve）：`save_staged` 寫成員之前 `refuse_before_store_form`。
*   值：`put_value` 一進就拒。沒有 HEAD 的 refine 用 `put_value` 寫當時的根（`universe.rs` 4927），那一處會拒。
*   根：`put_root` 一進就拒。一般提交與 pin 提交都經 `put_root`。
*   pin：evolve 走成員那一拒；commit 走 `put_root` 那一拒。
*   refine：只指向已經在倉裡的根時，寫的是 `put_commit`（4969）。`put_commit` 不呼叫 `refuse_before_store_form`。提交物件不是欄位的存法。
*   gc：`run_gc` 只對達不到的摘要 `remove_digest`，不寫物件，沒有這條拒絕。

編碼 3：`encoding_after_migration` 維持 3，migrate 推不到 12。拒絕文因此不點名 migrate，並寫明這倉是讀、不是寫。點名 migrate 的是宣告 ≥ 4、migrate 會推進到 12 的倉。

Q4。v0.93 夾具 migrate 之後寫 `r: c`，這次兩個建置都跑了。極點：migrate 之後 evolve 在 r 衝突、沒有東西可提交，讀 `[1, _, 3]`；同一支對新倉先提交 `main.n` 再 `r: c`，兩次都提交成功，讀 `[1, 2, 3]`。這份：migrate 之後提交成功，讀 `[1, 2, 3]`；新倉同樣讀 `[1, 2, 3]`。紀錄裡的 migrate 文句被 `head -c 300` 截過。截到的前綴：這份寫到 v0.183.0，極點寫到 v0.118.0。量測支持的原因就到這裡：同一套存法的讀回。v0.93 的交會當時存成沒有語法的答案，migrate 不把那個物件改寫成編碼 12 的形式，極點在 migrate 之後仍以 R2-M3 拒 `r: c`。編碼 12 把欄位存成成員寫下的定義，`r: c` 交會得上，讀數與新倉先寫 `main.n` 再寫 `r: c` 相同。r18 這一次是另一個見證，全樹是綠的。

Q5。根、秒數、盤點、量尺在 8.6。身分紅線四顆與 dependency 沒動。預定移動的 `q: { a: 1 + 1 }` 從 `a3b26d08258e009a474583ee1da1b76935aae0f11cb134ba541eecba7b185945` 到 `e92a4e90ce8cecb5f4da268e316fe86917d1678bac05c6fd012b3a567795763f`。`reddiff` 的 `other_diffs` 是 0：紅線輸出除此以外只差版本行與 `encoding=11` → `encoding=12`。§2 以外，這次沒有另見到該不動而動了的紅線根。盤點裡只差根的 166 列歸在第 4～8 條與 §1 的存法移動（路徑記號、讀者留程式碼、展開字面另成一根、標籤）。

由收下變成拒：1112 列逐列對過 `evolve`／`commit`／`pin rc=`、單字 `e`／`c`／`p`／`C` 加一位數、以及 `rc DD/DD` 的兩位數。形狀都對得上。極點為 0、這份非 0 的步驟是 0。反方向（極點非 0、這份為 0）11 個步驟、8 列：40 的提交、43 的第二次 evolve 與提交、72／73／74 的 pin、81 的後一次 evolve、480（`I-331`）與 590（`I-342`）的 `rc` 後段。這 8 列是極點拒、這份收下。帶 `bytes N` 的 117 列，`N` 兩邊相同。沒有印 `bytes` 的列，這次沒有另掃效應位元組；效應次數那幾支探針在全樹裡是綠的。

### 8.5 探針

沒有新探針，也沒有改探針。`a_committed_field_has_one_stored_form_probe_test.rs` blob 仍是 `44dac02bc758fd59a5e1a361b57f5eaf1d0555a4`（探針提交 `7f1ab859a3441df539425446fc9e437eabef3e2d`）。85 個舊探針的 `AMENDED 2026-12-18 for Q-185` 在那個提交裡，這次提交不再動。沒有 `#[ignore]`。

單獨跑：`cargo test --release --offline -p oo --test a_committed_field_has_one_stored_form_probe_test`，7 通過、0 失敗，6.60 秒。全樹裡同一套 7 通過、0 失敗、6.71 秒。g3 不在探針輸出裡，另用快照量：一個檔 `e0c0`，讀 `3 ; 3`，3.09 秒；每筆都提交 `e0c0e0c0`，讀 `3 ; 3`，3.23 秒，對 3.09 秒，`bound True`。

### 8.6 數字

機器 `gali-pc-26`，rustc 1.96.1（31fca3adb 2026-06-26），16 核，MemTotal 22354052 kB，SwapTotal 8388604 kB。磁碟開始與結束都是 937G、已用 154G、空 736G。鏈 2026-12-18T10:36:35+08:00 起，全樹 10:37:25–10:50:29，警告 10:50:29，conformance 10:50:54，紅線與 IO 10:51:11，Q4 與 cand 10:52:14，量尺 11:05:32，結束 `DONE` 11:19:30。`ulimit -v 16000000`。一次只有一個 cargo 用這份 `target/`。

訂單 `c4d0d6da6d04bdd352c4d8b9a0e06742dbf861bd`，父提交 `7f1ab85`，再上一層 `46be7630352b65fc573cec07d1170ede786d2670`（v0.183.0）。`git describe` 在乾淨訂單上是 `v0.183.0-1728-gc4d0d6d`。快照在索引還乾淨時烤上這個字，沒有 `+`，然後才把十個檔放回索引。快照 `/home/gali/tmp/q185/oo`，inode `36835232`，sha256 `d25501c7c0b22eb9ab492eacac31bfbf689080242d90c176fa6ba5951032f93d`，印 `oo v0.183.0-1728-gc4d0d6d`。極點 inode `35139253`，sha256 `310c3eb8482f2e1276635feda125f1b31386655244f2c8d19fbd9be2ff4619da`，mtime 2026-12-16 13:05:57 +0800，印 `oo v0.183.0`。結束時再對過，仍是這組。參考 worktree `/home/gali/nlang-baselines/q157-acc` 仍是 `463f490780e39d841b1e0a5d7a94aed9f8b5052a`。那裡的未提交探針改動留著，沒有 stash、reset、checkout。沒有推。沒有改父倉庫。

全樹 `cargo test --release --offline --workspace --no-fail-fast` rc 0。`sum_tree`：345270 位元組、8161 行、results 376、failed_result_lines 0、running 373、doc 3、通過 3228、失敗 0、忽略 0。效應次數：`a_field_read_again_is_done_once` 3／2.63 秒，`a_record_written_four_times` 4／7.08 秒，`an_effect_in_a_spread_is_done_once` 3／2.85 秒，`a_record_written_inside_is_one_node` 3／2.65 秒，`a_reader_of_one_of_two_alike` 3／2.12 秒，`two_effects_written_alike` 7／2.25 秒。三支線性成本：`a_coordinate_that_redoes_the_rest` 4 通過 19.45 秒，`a_label_that_went_one_reader_deep` 5 通過 13.90 秒，`a_name_read_before_it_was_written` 4 通過 13.31 秒。

`cargo check --release --offline` 與 `--target x86_64-pc-windows-gnu` 都是 0 error。對極點自己的 target：Linux 41／41，multiset 相同、順序相同，`warning:` 21／21，error 0。Windows 43／43，`warning:` 22／22，error 0。摘要兩邊相同：Linux interpreter 18 條警告、`cargo fix` 13，oo 1；Windows interpreter 19、`cargo fix` 14，oo 1。

conformance 三個新的空目錄：plain、`OO_Q170_SHADOW=1`、`=2`，各 213／213，rc 0，前後 `ls -A` 都是 0，紀錄裡沒有 shadow 命中。

身分紅線：`x: 0` `b74d775816f6b5be6cc152577b7556f6c8fdcc63433b0e31068cc2484a94ae0f`，`v: 1 + 1` `df91a8ad239ea8727c3a03a71eb4b0a787312b92306db4d8b124a73faaf40199`，`f: (x -> x + 1)` `258a1a08adfd0340cdbe103e4f4851bea107a67e298e72d6679badc0595bfd1f`，`k: { a: 1, _: 9 }` `420a0c9f4592b49ace8c8aacec690fd0a70953b1bd2158260e68c3acce710d9e`。dependency `c96c29378c9395936ea4999db37e9b6a28291b57a47d4c016ca3cdf6833fed3b`。IO 鏈兩邊都 `env -u Q125_A`、stdin `/dev/null`，都是 `N=2000 rc=0 root=577a47a8feb1021a`。

`cand181` 兩個建置同時跑，各 1112 行。`tcmp` 9 列，都變快：4（1.23→0.77）、17（1.25→0.8）、69（1.89→1.09）、70（5.05→3.03）、262（1.03→0.19）、263（5.81→0.56）、886（1.13→0.65）、893（1.42→0.27）、897（5.53→0.46）。`mcmp` 14 列：4（207→116）、16（110→65）、17（208→116）、27（124→79）、28（124→78）、69（132→57）、70（134→74）、864（80→107）、866（79→112）、867（80→111）、886（127→92）、898（123→92）、918（110→66）、919（110→66）。866 超過 1.4 倍，見 8.3。讀數分類與「沒有由收下變成拒」見 8.4。

量尺：引擎是這支快照，`--closed-only`，1024 個程式、26848 個排程。有差的 8 個都是 `G' merged: refused / - / - / -`，dangling 0。`classify0` 封閉程式的最嚴重標籤全是 0，G′ 合併拒收 8。`compare0.py` 對 `/home/gali/nlang-baselines/acc/q184/o_all_v183real.jsonl`：`programs in both 1024; worse 0`。轉移：329 root→same、327 same→same、141 bytes→same、124 refused→same、57 lost→same、27 mark→same、11 value→same、8 refused→refused。這份引擎自己的 classify 最嚴重計數是 0 加那 8 個兩邊都拒的 G′，不是把工單裡 v0.183.0 的最嚴重計數再抄一次。

oo 仍是 0.183.0，interpreter 與 parser 仍是 0.2.2。沒有改規格，沒有改文法。父目錄 `/home/gali/nlang` 沒有提交。

### 8.7 你認為需要改規格之處

§2 已列的四句，這次沒有改規格，留給驗收：

*   SPEC_10 §2.3.1、Q-092 款「寫不回語法就拒」改成「框存不下才拒」。
*   D131「the reader keeps the answer」、Q-146 款「交會的節點裡讀效應答案的欄位存答案」改成讀者存程式碼。抄過來的投影裡，路徑讀者已存程式碼；6063–6071 那一臂仍把「純的、非函式、非路徑、讀到交會節點裡效應答案」的欄位存成答案。規格那句要改的方向與這臂還差這一格。
*   SPEC_08 §4.2 補一句：讀欄位不是把記錄的標籤帶進結果。這份在走訪上做的是開放記錄不加自己的標籤；mA 仍在 Inbox。
*   存法的編碼 12，照 D112／D116／D126 的紀元寫法。

這次量測仍指著、而這張沒有修的：

*   `I-404` lens 讀者：一個檔存答案、分開提交存配方，讀數相同、根不同。v0.183.0 同。
*   量尺 G′ 合併欄的 8 個拒收。兩邊都拒，`compare0.py` 的 `worse` 是 0。原因這次沒有查。
*   編碼 3 的倉只讀。migrate 推不到 12，寫入不點名 migrate。要可寫是重定址那一張，不在這張。

## 9. 驗收（驗收方填）
