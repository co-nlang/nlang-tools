# 「這個根可能缺名字」有自己的旗標（Q-188 R-2）

探針：`crates/oo/tests/a_name_is_read_in_the_record_it_is_written_in_probe_test.rs`（不得修改；tools `dev` `db732a8`，加了 r9；其餘各節沒有動）。
前一份工單：`docs/a_name_is_read_in_the_record_it_is_written_in_r1_handover.md`，§9 是不受理的紀錄。
佇列：`nlang-spec/meta/WORK_QUEUE.md` §3「2026-12-24 — Q-188 R-1 不受理；R-2」。
**不須裁**：找 ⊥ 的那趟走與讀者讀到的必須相同，已經寫在 `SPEC_10` §2.3.1（D110）。漏的是參考，交付與參考逐字相同。這一形是前一輪的交付方在 Q3 回報的。

---

## 0. 判準

*   前兩份工單的判準照舊。
*   **只有根真的可能缺名字時，來源才等**：正在收進來的寫入、正在存的寫入。
*   **其餘的地方，根是完整的**：名字不在就是不在，和讀者讀到的一樣。找 ⊥ 的那趟走、聯集的探測都屬於這一種。

## 1. 缺陷（量前一輪交付 `93f972c`）

`b` 還沒寫：

| 寫入 | v0.183.0、v0.187.0 | 前一輪交付 |
| :-- | :-- | :-- |
| `s: { a: { ...b, m: 1 }, ...a } & { q: 1 }` | 不報 | 報 `#divergent at s`，之後每次提交都再報，還傳到讀它的欄位；讀數是對的 |
| `s: { a: { ...(b & { y: 2 }) }, ...(a & { y: 1 }) }` | 報 `#conflict at s.y` | 不報；之後寫 `b: { k: 1 }` **被拒收** |
| `s: { a: { ...(b & { y: 2 }) }, ...{ ...a, y: 1 }, z: 1 } \| #no` | `y` 是 ⊥ `#conflict` | 讀 `y: 1`，不報 |

*   矩陣 1125 形 × 四種寫法共 4500 格（`acc/acc188b/msg.py`，收 `evolve` 與 `commit` 印的字、結束碼、讀數）。前一輪交付：誤報發散 400 格、真衝突不報 188 格、新的拒收 64 格、衝突讀成值 8 格。兩個舊版都沒有這些。
*   **成因**：Q-188 的「先等」看的是 `ctx.memo_enabled == false`。那個旗標的意思是「別用快取」，三種地方會關它：根可能缺名字的（收寫入、存寫入）、找 ⊥ 的那趟走（`read_bottoms_with`）、聯集的探測（`eval.rs` 的兩個 `probe`，讀者那邊也會走到）。後兩種的根是完整的。
    *   那趟走讓來源等，框裡留著等的來源，查名字時又展開同一個框，繞回自己，報成發散；
    *   或者把已經注定的衝突藏起來，等 `b` 寫了才冒出來，看起來像是 `b` 造成的，於是拒收 `b`；
    *   聯集的探測讓來源等，那一支少了來源帶來的欄位，衝突就不見了。

## 2. 依據；會變的與不動的

*   **依據**：`SPEC_10` §2.3.1（D110：存語法不得讓衝突晚到），其餘同前。
*   **會變的**：§1 這些形的回報、拒收與讀數，回到 v0.183.0。
*   **不動的**：前兩份工單量過的三張矩陣（3300 形來源、1600 形同句交會、1210 形容器），讀數、根、位元組數逐格不變。

## 3. 射程＝不變式

*   **S10 名字還沒寫，不會被說成發散**（r9，144 形 × 兩種分組）：四種放 `a` 的地方、兩種內容、三種來源、六種容器，另有 `t`、`r` 讀那個記錄。
*   **S11 已經在那裡的衝突當場報，讀得到**（r9）。
*   **S12 之後寫那個名字，收得下，也讀得到**（r9）。
*   **S13 真的繞回自己的照樣報**，不管旁邊還缺不缺別的名字（r9 末三形）。
*   **這件事的每個入口**：凡是看 `memo_enabled` 的地方，各自是問「別用快取」還是「根可能缺名字」（Q1）。

## 4. 紅線（今天綠，必須保持綠）

*   前一份工單 §4 全部，加上本探針九支。

## 5. 必答（請在交付報告裡逐題回答）

*   **Q1** 列出 `memo_enabled` 的每個讀取處與每個設成 false 的地方，各說它問的是哪一件事，以及交付後看的是哪個旗標。
*   **Q2** 參考在 `universe.rs` 七處、`lib.rs` 一處立起新旗標。拿掉其中任一處，哪一形會變？逐處舉一形，或說明量不到。
*   **Q3** `evolve`、`commit` 印的字和 `oo eval` 讀到的，還有沒有不一致的形？找一形，或說明怎麼找的。

## 6. 明文不在射程內

*   前兩份工單 §6 照舊。
*   衝突只報一列，而且可能指到抄它的記錄（`r: { ...s }` 時報 `r.y`，不報 `s.y`）：v0.183.0 起就這樣，另記 `I-425`。

## 7. 探針完整性（沒有 `#[ignore]`：紅就是紅）

*   r9 單獨約 10 秒，整支約 50 秒。
*   **校準**（同一個測試執行檔，換引擎；r1～g7 的數字同前一份工單）：

    | | r9 |
    | :-- | --: |
    | v0.187.0 | 104（`b` 寫了之後 `k` 仍不見，`I-422` 的缺陷） |
    | v0.183.0 | 綠 |
    | 前一輪交付 | 364 |
    | 參考 | 綠 |

*   **變異**（驗收方量過，看 `acc/acc188b/`）：
    *   只在那趟走關掉「先等」、`Top` 重新排隊仍看 `memo_enabled`：`t: _.s.m` 誤報發散，再寫 `r: { ...s }` 被拒收；
    *   那趟走照樣等、只把發散也當成等：聯集讀 `y: 1`，真的繞圈不報。

## 參考實作；驗收方的量測

*   **參考**：tools 分支 `q188-ref` `56ed27f`（未推；`9deaaa0` 只加探針），在 `9d2cd41` 上：`EvalContext` 多一個 `root_is_short`；原來借用 `memo_enabled` 的三處（兩個展開迴圈、`Top` 重新排隊）改看它；條件收成一個函式 `source_waits`。三個檔，約三十行。
*   4500 格：上面四種全部歸零，訊息與拒收和 v0.183.0 逐格相同。讀數與舊版不同的格，是多讀到 `k`，或讀到舊版漏看的衝突。
*   全樹 384 個結果、3267 通過、3 失敗（`a_coordinate_that_redoes_the_rest` r2、`a_field_read_back_is_one_value` r2、`an_answer_read_where_it_lies` r1），單獨重跑全綠。全樹是四路並行，這幾支量時間或成本。
*   conformance 222／222 三種模式；身分紅線逐行相同；IO 鏈的根 `577a47a8feb1021a`；四十份掃描只差 `q117`；`cand181` 的讀數與前一輪參考相同；Q-187 的舊差分 0 格不同；Linux、Windows `cargo check` 0 error。
*   成本與前一輪參考相同（`acc/acc188b/cst_r2.out`）。

---

## 8. 交付回報（交付方填；本行以上一字不得動）

### 8.1 射程逐項對照

引擎從參考 `56ed27f` 取出三個檔：`eval.rs` `13f3c6fdcb8ce5b38eac9ab327514d099bcb4950`、`lib.rs` `fe3d0b463f90995f6c86d3c4bf93b41371dfcae3`、`universe.rs` `79da2a73ff89ed8cceb5852f7e80dfa35757c787`。`unify.rs` `4fdb2d299026db4b204cf47ec3cd4b9e30067ba8`、`value.rs` `ea9557e98c4be52907a0ab09cd444c00773f8fa9`、`oo/src/main.rs` `783d6fa29ae9cc90089091d313d1f482f273c372` 沒有動。探針 blob `a46b4288c238fa2059529e93b2b581a1fa95c547` 沒有動。`EvalContext` 多 `root_is_short`。兩個展開迴圈與 `Top` 重新排隊改看它，條件收成 `source_waits`。變異沒有重跑。4500 格、3300 形、1600 形、1210 形這次沒有重跑。

*   **名字還沒寫，不報發散。** `s: { a: { ...b, m: 1 }, ...a } & { q: 1 }`，再寫 `n: 1`。v0.183.0 與這版兩筆都不印 `#divergent`，同一顆根 `8d383e8bddc3fc7384f9b2fd6bc5562c7cf36073902899f688d1dc0f542c156c`，`_.s` 都是 `{ a: { m: 1 } m: 1 q: 1 }`。v0.187.0 也不印，讀數相同，根是 `0d08b55ccc4137d0bc709bf23e80bb944e12d51d930319d26c7578937def7724`。前一輪兩筆都印 `#divergent at s`，讀數相同，根與 v0.183.0 相同。

*   **衝突當場報，之後的名字收得下。** `s: { a: { ...(b & { y: 2 }) }, ...(a & { y: 1 }) }`，再寫 `b: { k: 1 }`。v0.183.0、v0.187.0、這版第一筆都印 `#conflict at s.y` 並收下，同一顆根 `6beea36ab33c493b5e3902b9c8e7a3964ea9b9bd6b8937f35ce154ae0d7e586e`。`_.s` 先是 `{ a: { y: 2 } y: _|_ ;; %cause: #conflict }`，寫了 `b` 之後是 `{ a: { k: 1 y: 2 } k: 1 y: _|_ ;; %cause: #conflict }`，第二筆也印 `#conflict at s.y`，evolve 與 commit 都是 0。前一輪第一筆印的是 `#divergent at s`，不是 `#conflict`，讀數已經是那個衝突；第二筆 evolve rc 1、`Nothing to commit`，`k` 沒進來，根 `e47b40f9763d689f6c1ba1591c7e9cd8ab98074efa6187961995d344c175c0f8`。

*   **聯集裡的衝突讀得到。** `s: { a: { ...(b & { y: 2 }) }, ...{ ...a, y: 1 }, z: 1 } | #no`。四版同一顆根 `f1936a2ba27de007cb5c60454cd9260c53a486de53915038af53d664b9c318ea`。v0.183.0、v0.187.0、這版都印 `#conflict at s.y`，`_.s` 是 `#no | { a: { y: 2 } y: _|_ ;; %cause: #conflict ;; Incompatible types: 1 vs 2 z: 1 }`，`_.s.y` 是 `_`。前一輪不印衝突，`_.s` 是 `#no | { a: { y: 2 } y: 1 z: 1 }`，`_.s.y` 是 `1 | _`。

*   **前一輪那句交會還在。** `k: "OUT"`、`a: { k: 1 }`、`s: { ...(a & { y: 1 }), z: k } & { q: 1 }`。v0.183.0、前一輪、這版同一顆根 `f6bc1d4239800e9f7b6b00dbbfb03c60766f7c8daf6d619fbe509ca22c11bcc8`，`_.s` 是 `{ k: 1 q: 1 y: 1 z: 1 }`。v0.187.0 的根 `f13473970d2e54b2b329081fbdc4fb59b6f7ae0399236daadafab6b2f5a99fcc`，`k` 不在。

### 8.2 順手改動（逐項指名）

沒有。只取出參考的三個檔。探針沒有動。

### 8.3 工單哪裡是錯的

全樹這次 385 個 `test result:`、3270 通過、0 失敗。工單寫 384 個結果、3267 通過、3 失敗（`a_coordinate_that_redoes_the_rest` r2、`a_field_read_back_is_one_value` r2、`an_answer_read_where_it_lies` r1）。那三支這次在全樹裡是綠的，所以沒有單獨重跑。前一輪是 3269 通過；多出來的 1 是這支探針裡新的 r9。本探針單獨 61.68 秒，工單寫整支約 50 秒、r9 約 10 秒；全樹裡 49.17 秒。r9 沒有再單獨計時。

`cand181` 這次 1112 列。`tgate`：`mcmp_rows 0`、`slow_rows 0`。

四十份掃描對目錄裡的 `*_acc187.txt`，去掉秒數之後仍是 8 份差，與前兩輪同一組：`i98_inb`、`i98_inv94`、`q106` 兩份、`q108`、`q117`、`q92` 的 `hunt5`、`q99`。工單寫只有 `q117`，那是對著重跑過的 v0.187.0 底稿；這次沒有重跑那份底稿，也沒有為了對上舊檔改引擎。對前一輪自己的掃描輸出，40 份裡 3 份位元組不同。`inv116` 與 `q118` 去掉秒數之後逐行相同。`q117` 兩行效應的根從 `72a0e5c54e86` 到 `6be9261bee0f`、從 `121f712aaf8c` 到 `d4baa9553ca5`，中間的 span 也換了，次數仍是 `2`。

名字還沒寫的那一形，v0.187.0 的根與 v0.183.0 不同，這版的根與 v0.183.0 相同。工單說回到 v0.183.0 的是回報、拒收與讀數。

### 8.4 工單指名要你回答的問題

**Q1.** 交付後，`memo_enabled` 只問「別用快取」。`root_is_short` 只問「這個根可能缺名字」。

還在讀 `memo_enabled` 的地方：

*   **`unify_internal`（`unify.rs` 2051）。** 引擎內部、旁邊有效應、或配方先留著時，這一次交會不進備忘。仍看 `memo_enabled`。
*   **`force_once_metered`（`lib.rs` 4903）。** 工作集上的座標快取，要備忘開著才記。仍看 `memo_enabled`。
*   **`force_memo`（`lib.rs` 5094）。** 備忘開著、而且沒有工作集，才用這一個快取。仍看 `memo_enabled`。
*   **`return_or_force`（`lib.rs` 6359）。** 工作集上的同一個座標讀一次。仍看 `memo_enabled`。

改看 `root_is_short` 的地方：

*   **`source_waits`（`eval.rs` 483）。** 兩個展開迴圈用它。根可能缺名字，而且這一讀落空或直接查不到，來源才留著等。⊥ 不等。
*   **`expand_combo_pending_once` 裡 `Top` 重新排隊（`eval.rs` 1589）。** 根可能缺名字，或正在演化一個已關閉的記錄，才把 `Top` 放回去。其餘當成沒有這一次展開。

設成 `memo_enabled = false` 的地方，以及交付後旁邊那個旗標：

*   **`subset_lte_inner` 的探測（`eval.rs` 1124）、`normalize_union_absorbing` 的探測（1223）。** 只問別用快取。探測從呼叫者複製上下文，不把 `root_is_short` 改成 true。讀者那邊的根是完整的，探測也不等。
*   **`read_bottoms_with`（`universe.rs` 5187）。** 只問別用快取。新的上下文裡 `root_is_short` 保持 false。找 ⊥ 的那趟走，根是完整的。
*   **`land_staged_spreads`（2965）、`land_delta_spreads`（3004）。** 正在收進來的寫入。兩個旗標都立：別用快取，而且根可能缺名字。
*   **`stored_as`（3347）、`pin_moves` 裡的 `observed`（3402）、`load_staged`（3756）、`commit` 裡交給 `project_for_commit` 的上下文（3921）。** 正在存的寫入，或在問存下去會不會動。兩個旗標都立。
*   **`literal_record`（5658）。** 把還寫成 thunk 的記錄字面打開。兩個旗標都立。參考在這裡把根標成可能缺名字。
*   **`eval_context`（`lib.rs` 4005）。** 引擎內部的上下文，根不是讀者那一個。兩個旗標都立。

**Q2.** 這次沒有逐處拿掉重跑。`universe.rs` 七處是 `land_staged_spreads`、`land_delta_spreads`、`stored_as`、`pin_moves`、`load_staged`、`commit`、`literal_record`，`lib.rs` 一處是 `eval_context`。逐處量不到。八處都留下，因為參考八處都立。工單 §7 的兩種變異也沒有重跑。

**Q3.** 上面三形，這版 `evolve` 印的字與整筆 `_.s` 對得上，而且與 v0.183.0 相同。名字還沒寫的那形兩筆都不印發散，讀到的是記錄。衝突那形印 `#conflict at s.y`，讀到的 `y` 是衝突，再寫 `b` 收得下。聯集那形印 `#conflict at s.y`，整筆的記錄臂是 `1 vs 2` 的衝突。`_.s.y` 在 v0.183.0、v0.187.0、這版都是 `_`，因為 `s` 是 `#no` 與那筆記錄的聯集；前一輪才是 `1 | _`。4500 格這次沒有重跑。本探針 r9 綠，它守的是印出的字與讀數。

### 8.5 探針

本探針單獨跑，`--test-threads=1`：9 通過，61.68 秒。全樹裡 49.17 秒。r1、r2、r3、r4、r6、r8、r9、g5、g7。

其餘是全樹裡的秒數，沒有再單獨跑。

*   Q-187：`a_field_s_writes_have_one_normal_form` 5／37.91 秒，`a_field_s_writes_are_no_worse` 2／132.96 秒，`a_root_field_that_reads_a_refusal_keeps_its_definition` 4／15.16 秒，`a_committed_field_has_one_stored_form` 8／6.82 秒。`a_pure_field_beside_an_effect_keeps_its_definition` 6／59.12 秒。
*   效應五支：`a_spread_is_the_record_it_spreads` 4／3.47 秒，`a_field_read_again_is_done_once` 3／2.75 秒，`a_spread_written_twice_is_written_twice` 4／3.19 秒，`a_root_spread_through_a_function_is_done_once` 3／1.40 秒，`a_name_read_through_a_function_is_read` 3／3.39 秒。
*   `a_coordinate_that_redoes_the_rest` 4／19.69 秒。

### 8.6 數字

快照 `/home/gali/tmp/q188r2/oo`，inode `37122138`，sha256 `94617e49a6fb6e8b09d4ac32d5aadaa10c8bd54f72d04e762167448d37e31aa6`，印 `oo v0.187.0-1779-gf4b8f2b`。極點 inode `37104114`，sha256 `04e3da09bd4ad9f9fa5b4bdb287f84dd581e109f7173f2c5b642a7896e0d3d72`，印 `oo v0.187.0`。兩顆在鏈的開頭與結尾都沒有換。快照在寫這一段之後沒有重建。

全樹 385 個結果行、3270 通過、0 失敗、0 忽略。執行列 382，文件測試 3。`tree.log` 354109 位元組、8360 行。

Linux `cargo check` 0 error、21 條警告，與 v0.187.0 多重集相同、次序相同（41／41）。Windows 0 error、22 條（43／43）。摘要沒換：Linux interpreter 18／cargo fix 13，oo 1；Windows interpreter 19／cargo fix 14，oo 1。

conformance 三個空目錄：plain、`OO_Q170_SHADOW=1`、`=2`，各 `222 vectors, 222 pass, 0 fail`。前後 `ls -A` 都是 0。三份日誌裡 `shadow` 這個字出現 0 次。

身分紅線與 v0.187.0 只差版本行。`x: 0` `b74d775816f6b5be6cc152577b7556f6c8fdcc63433b0e31068cc2484a94ae0f`，dependency `c96c29378c9395936ea4999db37e9b6a28291b57a47d4c016ca3cdf6833fed3b`，layout=9，encoding=12，`v: 1 + 1` `df91a8ad239ea8727c3a03a71eb4b0a787312b92306db4d8b124a73faaf40199`，q `e92a4e90ce8cecb5f4da268e316fe86917d1678bac05c6fd012b3a567795763f`，f `258a1a08adfd0340cdbe103e4f4851bea107a67e298e72d6679badc0595bfd1f`，k `420a0c9f4592b49ace8c8aacec690fd0a70953b1bd2158260e68c3acce710d9e`。IO 兩邊都是 `N=2000 rc=0 root=577a47a8feb1021a`。

`cand181` 兩個二進位同時跑，各 1112 行。量尺 `--closed-only`，1024 個程式、26848 個排程。最嚴重標籤全是 0，G′ 合併拒收 8，dangling 0。`compare` 對 `o_all_r6.jsonl`、`o_all_q187ref.jsonl` 都是 `programs in both 1024; worse 0`。兩份都是 1016 same→same、8 refused→refused。

`candclass`：只差根 6、步驟 14、讀數桶 1、其他 0。讀數桶那一列是 413，兩邊行尾都是 `[#true ;; %effect: #nondet, #true ;; %effect: #nondet]`，根 `005041c4af4f` 與 `d21a182defbc`。分桶把從第一個括號到行尾都算進讀數。步驟 14 列：版本 148、156、171；表的秒數 369、370；亂數 756；提交雜湊 812、813、815、816、818、820、823、824。812、813、815 的 `_.k` 兩邊都是 `7`，818 兩邊都是 `6`，816 兩邊都是衝突，820、823、824 兩邊都是 `_`。只差根的 6 列：612 是 `7159c37aff9c` → `2075a2784074`，讀數兩邊都是 `[#true ;; %effect: #io, #true ;; %effect: #io]`。其餘五列是 `#nondet`：440 `7fb3e6957a39` → `8cf082d95148`，467 `5883b73d0654` → `816ed10733b0`，631 `f9828b7cbf41` → `12795114e989`，632 `d6d65d29be61` → `939a241fa692`，649 `3e7c19dd53ab` → `1291589e9114`。`rcscan`：1112 列，accepted_stay 1767、refused_stay 63、翻轉 0、錯位 0。`bytescan`：117 列有 bytes 字樣，沒有 refused_to_accepted。

成本這次沒有重跑。三個 blob 與參考 `56ed27f` 相同，用驗收方的 `acc/acc188b/cst_r2.out`。

機器 `gali-pc-26`，rustc 1.96.1（31fca3adb 2026-06-26），16 核，MemTotal 22354052 kB，SwapTotal 8388604 kB。磁碟開始與結束都是 937G、已用 177G、空 713G。鏈 2026-12-24T12:01:46+08:00 起，烘 12:01:47，建置 12:01:51，本探針 12:02:10，抽樣 12:03:13，全樹 12:03:15–12:24:40，警告 12:24:40，conformance 12:24:50，紅線與 IO 12:25:08，cand 12:26:11，量尺 12:38:51，掃描 12:52:29，結束 `DONE` 12:56:18。`ulimit -v 16000000`。一次只有一個 cargo 用這份 `target/`。v0.187.0 的 `cargo check` 用驗證工作樹自己的 `target/`。`cand181` 是兩個行程同時跑。抽樣每個 `oo` 是 `ulimit -v 3000000`。

### 8.7 你認為需要改規格之處

沒有要加的規格句。依據是 `SPEC_10` §2.3.1（D110），其餘同前一份工單：§1.1，D118、D112、D131，`SYNTAX_03` §2 #1。`I-413`、`I-414`、`I-417`、`I-419`、`I-420`、`I-424`、`I-425` 留在外面。量尺那 8 個 G′ 拒收仍是拒收。

---

## 9. 驗收（驗收方填）

**受理（2026-12-24）。** 交付 `9ea6c91`。

*   **交付等於參考**：`crates/` 與 `9deaaa0` 沒有差別，探針 blob `a46b428` 沒動，§8 以上一字未動。關卡沿用驗收方對同一份原始碼跑過的結果（工單「驗收方的量測」）；交付方的全樹 3270 通過、0 失敗。
*   **探針外再量**（`acc/acc188c/`，三版引擎，都收 `evolve`、`commit` 印的字）：
    *   寫入次序：264 形 × 8 種寫法，判準是同一組寫入讀數必須相同。隨次序變的形：v0.183.0 40、v0.187.0 73、這版 27（去掉效應尾註之後數）。這版剩下的全帶效應，兩個舊版也都隨次序變，記 `I-426`。純值的形一個都沒有。
    *   比舊版多拒收的格，`k` 都真的是 1 對 2；舊版漏收。
    *   舊形 3344 格（`met2` 抽三分之一、`hunt` 抽三分之一）：印出的字與兩個舊版相同。
*   **Q2** 沒有逐處量，交付方照實寫了，驗收方也沒有量：八處旗標是不是每一處都必要，未知。不影響受理。
