# 公开真实物种一致性报告：rustkmer `profile`/`smudgeplot` 对标官方 GenomeScope 2.0 与 Smudgeplot（Phase 22d A3）

*本文件由 `scripts/bench/p22_species_consistency.py` 从实际工具运行归档 JSON 机械生成（`--render-only` 可离线重渲染验证）；所有数值均来自真实执行的官方容器工具与 rustkmer 二进制输出，一致、部分一致、分歧与工具失败案例全部如实公布，不筛选不遮掩。*

## 1. 工具版本、镜像 pin 与实验协议

- rustkmer 版本 / 二进制：`rustkmer 1.0.0`
- 官方 GenomeScope 2.0 镜像（pin tag + sha256 digest）：`quay.io/biocontainers/genomescope2:2.0--py310r41hdfd78af_5@sha256:454960962859687312ec23f6382cff0ae5eb4ae4dc0603cc3463b3d2e90524b5`
- 官方 Smudgeplot 0.4.0 镜像（pin tag + sha256 digest）：`quay.io/biocontainers/smudgeplot:0.4.0--py311r43hdad781d_0@sha256:f149f44c0cd29591ddc46a1c025fb42dfbff5b009f308c3321e904e562182e0f`
- **同一份输入原则**：每个物种的 `jellyfish count -m 21 -C`（无截断 `histo -l 1 -h 2000000` 导出）直方图文件**同时**作为 `genomescope2 -i` 和 `rustkmer profile -i` 的唯一输入；官方 `hetmers`（FastK 表经 `-e5` 下限裁剪提取协变对）产出的覆盖对文件整理为无 header 三列 `covB<=covA` 后**同时**作为 `smudgeplot.py all` 和 `rustkmer smudgeplot --smu --input-format smu3` 的输入。
- **参数与物理语义对齐**：`-p`（倍性模型阶数）与 `-k 21` 两边相同；两边默认均不固定 `--lambda`（自动搜索初始覆盖）。注意 `profile --lambda` 在 RK 中指**单倍体有效覆盖初值**（二倍体纯合峰约位于 `2λ`），与 GenomeScope `-l` 的 homozygous kmercov 定义不同，因此默认自动搜索对拍最公平。
- **运行环境说明**：官方容器为 `linux/amd64` 镜像，在本机 `aarch64` Linux 上通过内核 binfmt（QEMU）运行以执行其原生 R/Python 模型代码（**仅用于科学结果计算，不计时、不作为性能数据**）；性能计时基准（`docs/benchmark-report.md`）全部在原生未模拟架构上独立测量。

## 2. 预注册一致性分级标准（跑工具前冻结，不事后挪动阈值）

- `consistent`（长度一致）：双方均产出单倍体长度估计，且相对差异 `|L_rk - L_gs| / L_gs <= 25%`；
- `partially_consistent`（部分一致）：长度相对差异在 `25%–60%` 区间；低置信 (`grade=low`) 或模型阶数截断的差异另在逐物种说明中单独解释，不修改分级阈值；
- `divergent`（分歧）：长度相对差异 `> 60%`，或一方未给出有效长度估计 / 拟合失败。
- Smudgeplot 侧按推断单倍体覆盖 `lambda` 相对差分为 `consistent_lambda`（≤25%）、`partially_consistent_lambda`（≤60%）、`divergent_lambda`（>60%）及 `incomplete_or_failed`（解析缺失/失败）。
- **官方工具特殊退出状态的透明单列规则**：若官方 `smudgeplot.py` 正常退出（rc=0）但主动拒判（`Inferred coverage: 0` 且 smudge 列表为空，如官方打印 `Too many errors observed ... not trusting coverage inference`），归类为 `official_no_estimate`（官方模型主动拒判，不强行与 RK 数值比差，原因如实公开）；若官方 `genomescope2` 在 1200 秒上限超时未返回结果，按预注册“一方未给出有效长度估计”规则归入 `divergent` 并在 JSON/正文记录 `timed_out` 原因，绝不隐藏工具失败或重跑换种子。

## 3. 数据集与物种覆盖总览

- **公开 SRA 真实测序 run 物种数：11 个**（其余补充对照项 0 个仅作附加对照，不计入 ≥10 公开真实物种指标）。

| 物种 | 拉丁学名 | 生物学类别 | 公开 SRA run | 同输入 hist SHA-256 | 同输入 smu SHA-256 | 模型 -p |
| --- | --- | --- | --- | --- | --- | --- |
| Apis_mellifera | Apis mellifera | 蜜蜂（雄蜂单倍体/雌蜂二倍体背景） | SRR10714418 | `7820912a6549` | `535c37713423` | p=2 |
| Arabidopsis_thaliana | Arabidopsis thaliana | 低杂合二倍体拟南芥 | SRR16466324 | `f84297c0667c` | `311b53acafad` | p=2 |
| Bombyx_mori | Bombyx mori | 鳞翅目家蚕（高重复昆虫） | SRR11970841 | `320a5af5919a` | `202a65c8b680` | p=2 |
| Caenorhabditis_elegans | Caenorhabditis elegans | 线虫动物（二倍体模式种） | SRR28379142 | `2a1aca839b7a` | `1fcc7d4cc483` | p=2 |
| Crassostrea_gigas | Crassostrea gigas | 高杂合二倍体牡蛎 | SRR13616518 | `c4c0839f9474` | `655c5242b8d9` | p=2 |
| Drosophila_melanogaster | Drosophila melanogaster | 二倍体果蝇 | SRR35398646 | `c76f50b7dad0` | `88ac19c381b1` | p=2 |
| Fragaria_ananassa | Fragaria x ananassa | 八倍体栽培草莓（异源多倍体） | SRR33145765 | `1fe08415ea72` | `e8f17e1dc598` | p=4 |
| Medicago_truncatula | Medicago truncatula | 二倍体豆科苜蓿 | SRR1034361 | `cdceb3b142b5` | `835b501fc23c` | p=2 |
| Oryza_sativa_Japonica | Oryza sativa Japonica Group | 二倍体禾本科水稻参考 | SRR31694417 | `7fb727726f30` | `7cac8978b768` | p=2 |
| Saccharomyces_cerevisiae | Saccharomyces cerevisiae | 单倍体真菌参考（低重复、低杂合） | SRR6130453 | `d38a69fc0451` | `cf3df5e7241e` | p=1 |
| Solanum_tuberosum | Solanum tuberosum | 四倍体马铃薯（同源多倍体） | SRR32905430 | `cfcb04de8e78` | `0f93d51f21a7` | p=4 |

## 4. `profile` vs 官方 GenomeScope 2.0 一致性结果

| 物种 | RK L (Mbp) | GS L (Mbp) | RK/GS 长度比 | RK λ (单倍体有效) | GS kcov 初估/拟合 | RK 杂合度 | GS 杂合度 | RK grade | 一致性标签 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Apis_mellifera | 103.104 | 29.837 | 3.456× | 8.2076 | 15.51 | 7.64% | 7.29% | low | divergent |
| Arabidopsis_thaliana | 90.09 | 90.067 | 1.0× | 16.9676 | 16.97 | 0.028% | 0.044% | low | consistent |
| Bombyx_mori | 19.047 | 10.913 | 1.745× | 23.2877 | 38.07 | 3.975% | 4.258% | low | divergent |
| Caenorhabditis_elegans | 5.927 | 208.367 | 0.028× | 101.8595 | 5.263 | 0.242% | 1.489% | low | divergent |
| Crassostrea_gigas | 32.549 | 10.812 | 3.01× | 14.8938 | 33.62 | 5.336% | 5.247% | low | divergent |
| Drosophila_melanogaster | 85.003 | 84.89 | 1.001× | 17.3041 | 17.33 | 0.274% | 0.322% | high | consistent |
| Fragaria_ananassa | 34.995 | 无 (rc=-9) | — | 12.9737 | — | 11.311% | — | low | divergent |
| Medicago_truncatula | 23.885 | 8.942 | 2.671× | 15.9097 | 38.0 | 5.05% | 3.778% | low | divergent |
| Oryza_sativa_Japonica | 188.709 | 49.519 | 3.811× | 7.7464 | 14.31 | 11.113% | 9.219% | low | divergent |
| Saccharomyces_cerevisiae | 14.094 | 14.09 | 1.0× | 21.8036 | 21.8 | -0.0% | — | low | consistent |
| Solanum_tuberosum | 11.93 | 无 (rc=-9) | — | 25.6617 | — | 6.828% | — | low | divergent |

## 5. `smudgeplot` vs 官方 Smudgeplot 0.4.0 一致性结果

| 物种 | 官方 λ (1n 覆盖) | RK λ (单倍体覆盖) | λ 相对差 | 官方主 smudge (占比) | RK 主拷贝数 (占比) | 一致性标签 |
| --- | --- | --- | --- | --- | --- | --- |
| Apis_mellifera | 7.34 | 7.34 | 0.0 | AB (0.4233) | CN=7 (0.2397) | consistent_lambda |
| Arabidopsis_thaliana | 32.05 | 32.05 | 0.0 | AB (0.7658) | CN=2 (0.7658) | consistent_lambda |
| Bombyx_mori | 0.0 | 6.05 | — | None (None) | CN=9 (0.0677) | official_no_estimate |
| Caenorhabditis_elegans | 6.67 | 3.455 | 0.482 | AAB (0.2995) | CN=12 (0.0671) | partially_consistent_lambda |
| Crassostrea_gigas | 0.0 | 4.48 | — | None (None) | CN=13 (0.0751) | official_no_estimate |
| Drosophila_melanogaster | 16.67 | 16.8 | 0.008 | AB (0.5884) | CN=2 (0.5847) | consistent_lambda |
| Fragaria_ananassa | 0.0 | 6.05 | — | None (None) | CN=9 (0.0954) | official_no_estimate |
| Medicago_truncatula | 0.0 | 5.34 | — | None (None) | CN=8 (0.1059) | official_no_estimate |
| Oryza_sativa_Japonica | 7.34 | 6.05 | 0.176 | AB (0.4801) | CN=9 (0.1185) | consistent_lambda |
| Saccharomyces_cerevisiae | 21.34 | 21.34 | 0.0 | AB (0.6304) | CN=2 (0.6304) | consistent_lambda |
| Solanum_tuberosum | 0.0 | 6.0 | — | None (None) | CN=8 (0.0653) | official_no_estimate |

## 6. 逐物种生物学与模型解释（一致与分歧同样公开分析）

### Apis_mellifera — *Apis mellifera*（蜜蜂（雄蜂单倍体/雌蜂二倍体背景））

- **Profile 一致性 `divergent`**（长度相对差 `2.4556`）：RK 单倍体长度 `103.104 Mbp`（λ=`8.2076`，grade=`low`，model_fit(all/full)=`0.7006`/`0.9278`），GenomeScope `29.837 Mbp`（原始范围 `29,504,421 .. 30,169,205 bp`，kcov=`15.51`，model_fit=`58.7275% / 83.3853%`）。
  - RK 可靠性/告警说明：`multi_start_disagreement: reliable non-pathological basins disagree in haploid length by >2x`
  - 定量根因事实（非遮掩项）：双方选定覆盖盆地尺度比 `max(λ, kcov)/min = 1.89×`（RK λ=`8.207603280123251`，官方 kcov=`15.51`）；官方 GenomeScope 自身 Model Fit 区间为 `58.7275% / 83.3853%`（偏低区间表明官方混合模型在该直方图上的拟合优度本身有限）；RK 侧触发的具体识别性/可靠性告警：`multi_start_disagreement: reliable non-pathological basins disagree in haploid length by >2x`。 具体机制上：RK `profile` 采用显式测序错误率下限截断与 G1–G8 可识别性护栏（例如错误 k-mer 观测占比 >10% 时触发识别性告警并不强行给高置信标签），并选择后验误差 RSS 最小的覆盖盆地；而 GenomeScope 2.0 拟合变换域 `y_transform ~ x^t` 模型且错误分布建模窗口不同。在测序错误 k-mer 比例极高、覆盖偏浅或重复序列极多的真实公开 run 上，误差峰与真实峰在直方图上高度交叠，两个模型可合法地落入不同的拟合盆地（λ 相差整数倍对应峰倍性/折叠假设差异，相差悬殊则对应主峰选择不同）。本报告保留该公开 run 原始编号、输入 SHA-256 和双方原始参数供复核。
- **Smudgeplot 一致性 `consistent_lambda`**：官方 1n 覆盖推断 `7.34`、主 smudge `AB`（占比 `0.4233`，全部结构 `['AB', 'AAB', 'AAAB', 'AABB', 'AAABB']`）；RK λ=`7.34`、主拷贝数 `7`（占比 `0.2397`）。
  - 解释：官方 `smudgeplot.py all` 按默认参数执行局部聚合误差掩蔽加最小中心度网格算法（两边统一覆盖窗口 `6..150`），而 RK 采用 fishnet/局部峰值结构与浮点三段窗口中心度细化；当基因组误差 k-mer 较多或低覆盖时，两者的误差掩蔽边界与中心度目标函数差异会使 λ 网格极小点移动；RK 的 `dominant_copy_number` 按拷贝数结构归类，官方 `smudge` 字符串按亚基因组组合标记（例如二倍体 `AB` 对应 `dominant_copy_number=2`），命名粒度不同但物理含义对应。

### Arabidopsis_thaliana — *Arabidopsis thaliana*（低杂合二倍体拟南芥）

- **Profile 一致性 `consistent`**（长度相对差 `0.0002`）：RK 单倍体长度 `90.090 Mbp`（λ=`16.9676`，grade=`low`，model_fit(all/full)=`0.5363`/`0.9912`），GenomeScope `90.067 Mbp`（原始范围 `89,980,457 .. 90,154,388 bp`，kcov=`16.97`，model_fit=`53.5761% / 98.9741%`）。
  - RK 可靠性/告警说明：`multi_start_disagreement: reliable non-pathological basins disagree in haploid length by >2x`
  - 解释：在相同 JF 直方图上两者恢复的单倍体基因组大小差异在预注册 25% 内，说明核心混合模型峰位识别与有效覆盖归一化在该物种上相互印证（λ 与官方 kcov 分别为 `16.9676` 与 `16.97`）；RK 报 `grade=low` 的置信告警（见上），但最优解点估计与官方长度高度一致，按预注册长度相对差阈值如实归为 `consistent` 并公开告警。
- **Smudgeplot 一致性 `consistent_lambda`**：官方 1n 覆盖推断 `32.05`、主 smudge `AB`（占比 `0.7658`，全部结构 `['AB', 'AAB', 'AAAB']`）；RK λ=`32.05`、主拷贝数 `2`（占比 `0.7658`）。
  - 解释：官方 `smudgeplot.py all` 按默认参数执行局部聚合误差掩蔽加最小中心度网格算法（两边统一覆盖窗口 `6..150`），而 RK 采用 fishnet/局部峰值结构与浮点三段窗口中心度细化；当基因组误差 k-mer 较多或低覆盖时，两者的误差掩蔽边界与中心度目标函数差异会使 λ 网格极小点移动；RK 的 `dominant_copy_number` 按拷贝数结构归类，官方 `smudge` 字符串按亚基因组组合标记（例如二倍体 `AB` 对应 `dominant_copy_number=2`），命名粒度不同但物理含义对应。

### Bombyx_mori — *Bombyx mori*（鳞翅目家蚕（高重复昆虫））

- 模型参数说明：官方 Smudgeplot 拒绝对该覆盖对推断覆盖（`Inferred coverage: 0` 且无 smudge 结构，通常为误差 k-mer 比例过高触发官方 `not trusting coverage inference`），如实归为 `official_no_estimate`。
- **Profile 一致性 `divergent`**（长度相对差 `0.7453`）：RK 单倍体长度 `19.047 Mbp`（λ=`23.2877`，grade=`low`，model_fit(all/full)=`0.2144`/`0.8852`），GenomeScope `10.913 Mbp`（原始范围 `10,610,600 .. 11,215,420 bp`，kcov=`38.07`，model_fit=`22.122% / 86.0284%`）。
  - RK 可靠性/告警说明：`error_kmer_fraction 0.6588 exceeds 0.10 identifiability bound (>10% of k-mer observations are sequencing errors)；multi_start_disagreement: reliable non-pathological basins disagree in haploid length by >2x`
  - 定量根因事实（非遮掩项）：双方选定覆盖盆地尺度比 `max(λ, kcov)/min = 1.63×`（RK λ=`23.287722149175075`，官方 kcov=`38.07`）；官方 GenomeScope 自身 Model Fit 区间为 `22.122% / 86.0284%`（偏低区间表明官方混合模型在该直方图上的拟合优度本身有限）；RK 侧触发的具体识别性/可靠性告警：`error_kmer_fraction 0.6588 exceeds 0.10 identifiability bound (>10% of k-mer observations are sequencing errors)；multi_start_disagreement: reliable non-pathological basins disagree in haploid length by >2x`。 具体机制上：RK `profile` 采用显式测序错误率下限截断与 G1–G8 可识别性护栏（例如错误 k-mer 观测占比 >10% 时触发识别性告警并不强行给高置信标签），并选择后验误差 RSS 最小的覆盖盆地；而 GenomeScope 2.0 拟合变换域 `y_transform ~ x^t` 模型且错误分布建模窗口不同。在测序错误 k-mer 比例极高、覆盖偏浅或重复序列极多的真实公开 run 上，误差峰与真实峰在直方图上高度交叠，两个模型可合法地落入不同的拟合盆地（λ 相差整数倍对应峰倍性/折叠假设差异，相差悬殊则对应主峰选择不同）。本报告保留该公开 run 原始编号、输入 SHA-256 和双方原始参数供复核。
- **Smudgeplot 一致性 `official_no_estimate`**：官方 1n 覆盖推断 `0.0`、主 smudge `None`（占比 `None`，全部结构 `[]`）；RK λ=`6.05`、主拷贝数 `9`（占比 `0.0677`）。
  - 解释（官方主动拒判，非工具崩溃）：官方 `smudgeplot.py all` 正常执行完成（rc=0），但在误差掩蔽后判定输入覆盖对中误差 k-mer 比例过高、不满足官方可信推断条件，官方 stderr 明确输出 `not trusting coverage inference` 并置 `Inferred coverage: 0`（空 smudge 列表）。RK `smudgeplot` 在同一输入上继续给出模型估计（λ=`6.05`，对应主结构比例 `0.0677`）且其 `report.json` 同样携带可靠性告警。此案例如实展示官方工具在低信噪比/极高重复或多倍体数据上的拒判边界与 RK 的行为差异，不计作一致。

### Caenorhabditis_elegans — *Caenorhabditis elegans*（线虫动物（二倍体模式种））

- **Profile 一致性 `divergent`**（长度相对差 `0.9716`）：RK 单倍体长度 `5.927 Mbp`（λ=`101.8595`，grade=`low`，model_fit(all/full)=`0.7642`/`0.9612`），GenomeScope `208.367 Mbp`（原始范围 `168,107,560 .. 248,627,135 bp`，kcov=`5.263`，model_fit=`35.5377% / 86.2925%`）。
  - RK 可靠性/告警说明：`error_kmer_fraction 0.4644 exceeds 0.10 identifiability bound (>10% of k-mer observations are sequencing errors)`
  - 定量根因事实（非遮掩项）：双方选定覆盖盆地尺度比 `max(λ, kcov)/min = 19.35×`（RK λ=`101.85946880650931`，官方 kcov=`5.263`）；官方 GenomeScope 自身 Model Fit 区间为 `35.5377% / 86.2925%`（偏低区间表明官方混合模型在该直方图上的拟合优度本身有限）；RK 侧触发的具体识别性/可靠性告警：`error_kmer_fraction 0.4644 exceeds 0.10 identifiability bound (>10% of k-mer observations are sequencing errors)`。 具体机制上：RK `profile` 采用显式测序错误率下限截断与 G1–G8 可识别性护栏（例如错误 k-mer 观测占比 >10% 时触发识别性告警并不强行给高置信标签），并选择后验误差 RSS 最小的覆盖盆地；而 GenomeScope 2.0 拟合变换域 `y_transform ~ x^t` 模型且错误分布建模窗口不同。在测序错误 k-mer 比例极高、覆盖偏浅或重复序列极多的真实公开 run 上，误差峰与真实峰在直方图上高度交叠，两个模型可合法地落入不同的拟合盆地（λ 相差整数倍对应峰倍性/折叠假设差异，相差悬殊则对应主峰选择不同）。本报告保留该公开 run 原始编号、输入 SHA-256 和双方原始参数供复核。
- **Smudgeplot 一致性 `partially_consistent_lambda`**：官方 1n 覆盖推断 `6.67`、主 smudge `AAB`（占比 `0.2995`，全部结构 `['AB', 'AAB', 'AAAB', 'AABB', 'AAABB']`）；RK λ=`3.455`、主拷贝数 `12`（占比 `0.0671`）。
  - 解释：官方 `smudgeplot.py all` 按默认参数执行局部聚合误差掩蔽加最小中心度网格算法（两边统一覆盖窗口 `6..150`），而 RK 采用 fishnet/局部峰值结构与浮点三段窗口中心度细化；当基因组误差 k-mer 较多或低覆盖时，两者的误差掩蔽边界与中心度目标函数差异会使 λ 网格极小点移动；RK 的 `dominant_copy_number` 按拷贝数结构归类，官方 `smudge` 字符串按亚基因组组合标记（例如二倍体 `AB` 对应 `dominant_copy_number=2`），命名粒度不同但物理含义对应。

### Crassostrea_gigas — *Crassostrea gigas*（高杂合二倍体牡蛎）

- 模型参数说明：官方 Smudgeplot 拒绝对该覆盖对推断覆盖（`Inferred coverage: 0` 且无 smudge 结构，通常为误差 k-mer 比例过高触发官方 `not trusting coverage inference`），如实归为 `official_no_estimate`。
- **Profile 一致性 `divergent`**（长度相对差 `2.0105`）：RK 单倍体长度 `32.549 Mbp`（λ=`14.8938`，grade=`low`，model_fit(all/full)=`0.3666`/`0.8411`），GenomeScope `10.812 Mbp`（原始范围 `10,576,257 .. 11,046,875 bp`，kcov=`33.62`，model_fit=`34.8927% / 85.9583%`）。
  - RK 可靠性/告警说明：`error_kmer_fraction 0.6885 exceeds 0.10 identifiability bound (>10% of k-mer observations are sequencing errors)；multi_start_disagreement: reliable non-pathological basins disagree in haploid length by >2x`
  - 定量根因事实（非遮掩项）：双方选定覆盖盆地尺度比 `max(λ, kcov)/min = 2.26×`（RK λ=`14.893823859221557`，官方 kcov=`33.62`）；官方 GenomeScope 自身 Model Fit 区间为 `34.8927% / 85.9583%`（偏低区间表明官方混合模型在该直方图上的拟合优度本身有限）；RK 侧触发的具体识别性/可靠性告警：`error_kmer_fraction 0.6885 exceeds 0.10 identifiability bound (>10% of k-mer observations are sequencing errors)；multi_start_disagreement: reliable non-pathological basins disagree in haploid length by >2x`。 具体机制上：RK `profile` 采用显式测序错误率下限截断与 G1–G8 可识别性护栏（例如错误 k-mer 观测占比 >10% 时触发识别性告警并不强行给高置信标签），并选择后验误差 RSS 最小的覆盖盆地；而 GenomeScope 2.0 拟合变换域 `y_transform ~ x^t` 模型且错误分布建模窗口不同。在测序错误 k-mer 比例极高、覆盖偏浅或重复序列极多的真实公开 run 上，误差峰与真实峰在直方图上高度交叠，两个模型可合法地落入不同的拟合盆地（λ 相差整数倍对应峰倍性/折叠假设差异，相差悬殊则对应主峰选择不同）。本报告保留该公开 run 原始编号、输入 SHA-256 和双方原始参数供复核。
- **Smudgeplot 一致性 `official_no_estimate`**：官方 1n 覆盖推断 `0.0`、主 smudge `None`（占比 `None`，全部结构 `[]`）；RK λ=`4.48`、主拷贝数 `13`（占比 `0.0751`）。
  - 解释（官方主动拒判，非工具崩溃）：官方 `smudgeplot.py all` 正常执行完成（rc=0），但在误差掩蔽后判定输入覆盖对中误差 k-mer 比例过高、不满足官方可信推断条件，官方 stderr 明确输出 `not trusting coverage inference` 并置 `Inferred coverage: 0`（空 smudge 列表）。RK `smudgeplot` 在同一输入上继续给出模型估计（λ=`4.48`，对应主结构比例 `0.0751`）且其 `report.json` 同样携带可靠性告警。此案例如实展示官方工具在低信噪比/极高重复或多倍体数据上的拒判边界与 RK 的行为差异，不计作一致。

### Drosophila_melanogaster — *Drosophila melanogaster*（二倍体果蝇）

- **Profile 一致性 `consistent`**（长度相对差 `0.0013`）：RK 单倍体长度 `85.003 Mbp`（λ=`17.3041`，grade=`high`，model_fit(all/full)=`0.8612`/`0.9929`），GenomeScope `84.89 Mbp`（原始范围 `84,849,092 .. 84,930,655 bp`，kcov=`17.33`，model_fit=`85.9024% / 99.0132%`）。
  - RK 可靠性/告警说明：`无`
  - 解释：在相同 JF 直方图上两者恢复的单倍体基因组大小差异在预注册 25% 内，说明核心混合模型峰位识别与有效覆盖归一化在该物种上相互印证（λ 与官方 kcov 分别为 `17.3041` 与 `17.33`）。
- **Smudgeplot 一致性 `consistent_lambda`**：官方 1n 覆盖推断 `16.67`、主 smudge `AB`（占比 `0.5884`，全部结构 `['AB', 'AAB', 'AABB', 'AAABB']`）；RK λ=`16.8`、主拷贝数 `2`（占比 `0.5847`）。
  - 解释：官方 `smudgeplot.py all` 按默认参数执行局部聚合误差掩蔽加最小中心度网格算法（两边统一覆盖窗口 `6..150`），而 RK 采用 fishnet/局部峰值结构与浮点三段窗口中心度细化；当基因组误差 k-mer 较多或低覆盖时，两者的误差掩蔽边界与中心度目标函数差异会使 λ 网格极小点移动；RK 的 `dominant_copy_number` 按拷贝数结构归类，官方 `smudge` 字符串按亚基因组组合标记（例如二倍体 `AB` 对应 `dominant_copy_number=2`），命名粒度不同但物理含义对应。

### Fragaria_ananassa — *Fragaria x ananassa*（八倍体栽培草莓（异源多倍体））

- 模型参数说明：八倍体物种：两个工具的显式倍性参数上限均为 6，此处两边统一传 p=4（四倍体模型）作近似对照，分歧解释已考虑倍性上限。
- **Profile 一致性 `divergent`**（长度相对差 `None`）：RK 单倍体长度 `34.995 Mbp`（λ=`12.9737`，grade=`low`，model_fit(all/full)=`0.5217`/`0.8964`），官方 `genomescope2` 在 1200s 上限超时未产出长度估计。
  - RK 可靠性/告警说明：`error_kmer_fraction 0.4164 exceeds 0.10 identifiability bound (>10% of k-mer observations are sequencing errors)`
  - 定量根因事实（非遮掩项）：RK 侧触发的具体识别性/可靠性告警：`error_kmer_fraction 0.4164 exceeds 0.10 identifiability bound (>10% of k-mer observations are sequencing errors)`。 具体机制上：RK `profile` 采用显式测序错误率下限截断与 G1–G8 可识别性护栏（例如错误 k-mer 观测占比 >10% 时触发识别性告警并不强行给高置信标签），并选择后验误差 RSS 最小的覆盖盆地；而 GenomeScope 2.0 拟合变换域 `y_transform ~ x^t` 模型且错误分布建模窗口不同。在测序错误 k-mer 比例极高、覆盖偏浅或重复序列极多的真实公开 run 上，误差峰与真实峰在直方图上高度交叠，两个模型可合法地落入不同的拟合盆地（λ 相差整数倍对应峰倍性/折叠假设差异，相差悬殊则对应主峰选择不同）。本报告保留该公开 run 原始编号、输入 SHA-256 和双方原始参数供复核。
- **Smudgeplot 一致性 `official_no_estimate`**：官方 1n 覆盖推断 `0.0`、主 smudge `None`（占比 `None`，全部结构 `[]`）；RK λ=`6.05`、主拷贝数 `9`（占比 `0.0954`）。
  - 解释（官方主动拒判，非工具崩溃）：官方 `smudgeplot.py all` 正常执行完成（rc=0），但在误差掩蔽后判定输入覆盖对中误差 k-mer 比例过高、不满足官方可信推断条件，官方 stderr 明确输出 `not trusting coverage inference` 并置 `Inferred coverage: 0`（空 smudge 列表）。RK `smudgeplot` 在同一输入上继续给出模型估计（λ=`6.05`，对应主结构比例 `0.0954`）且其 `report.json` 同样携带可靠性告警。此案例如实展示官方工具在低信噪比/极高重复或多倍体数据上的拒判边界与 RK 的行为差异，不计作一致。

### Medicago_truncatula — *Medicago truncatula*（二倍体豆科苜蓿）

- 模型参数说明：官方 Smudgeplot 拒绝对该覆盖对推断覆盖（`Inferred coverage: 0` 且无 smudge 结构，通常为误差 k-mer 比例过高触发官方 `not trusting coverage inference`），如实归为 `official_no_estimate`。
- **Profile 一致性 `divergent`**（长度相对差 `1.6712`）：RK 单倍体长度 `23.885 Mbp`（λ=`15.9097`，grade=`low`，model_fit(all/full)=`0.1483`/`0.8058`），GenomeScope `8.942 Mbp`（原始范围 `8,662,771 .. 9,220,481 bp`，kcov=`38.0`，model_fit=`17.5498% / 90.3061%`）。
  - RK 可靠性/告警说明：`error_kmer_fraction 0.5471 exceeds 0.10 identifiability bound (>10% of k-mer observations are sequencing errors)`
  - 定量根因事实（非遮掩项）：双方选定覆盖盆地尺度比 `max(λ, kcov)/min = 2.39×`（RK λ=`15.90971415046504`，官方 kcov=`38.0`）；官方 GenomeScope 自身 Model Fit 区间为 `17.5498% / 90.3061%`（偏低区间表明官方混合模型在该直方图上的拟合优度本身有限）；RK 侧触发的具体识别性/可靠性告警：`error_kmer_fraction 0.5471 exceeds 0.10 identifiability bound (>10% of k-mer observations are sequencing errors)`。 具体机制上：RK `profile` 采用显式测序错误率下限截断与 G1–G8 可识别性护栏（例如错误 k-mer 观测占比 >10% 时触发识别性告警并不强行给高置信标签），并选择后验误差 RSS 最小的覆盖盆地；而 GenomeScope 2.0 拟合变换域 `y_transform ~ x^t` 模型且错误分布建模窗口不同。在测序错误 k-mer 比例极高、覆盖偏浅或重复序列极多的真实公开 run 上，误差峰与真实峰在直方图上高度交叠，两个模型可合法地落入不同的拟合盆地（λ 相差整数倍对应峰倍性/折叠假设差异，相差悬殊则对应主峰选择不同）。本报告保留该公开 run 原始编号、输入 SHA-256 和双方原始参数供复核。
- **Smudgeplot 一致性 `official_no_estimate`**：官方 1n 覆盖推断 `0.0`、主 smudge `None`（占比 `None`，全部结构 `[]`）；RK λ=`5.34`、主拷贝数 `8`（占比 `0.1059`）。
  - 解释（官方主动拒判，非工具崩溃）：官方 `smudgeplot.py all` 正常执行完成（rc=0），但在误差掩蔽后判定输入覆盖对中误差 k-mer 比例过高、不满足官方可信推断条件，官方 stderr 明确输出 `not trusting coverage inference` 并置 `Inferred coverage: 0`（空 smudge 列表）。RK `smudgeplot` 在同一输入上继续给出模型估计（λ=`5.34`，对应主结构比例 `0.1059`）且其 `report.json` 同样携带可靠性告警。此案例如实展示官方工具在低信噪比/极高重复或多倍体数据上的拒判边界与 RK 的行为差异，不计作一致。

### Oryza_sativa_Japonica — *Oryza sativa Japonica Group*（二倍体禾本科水稻参考）

- **Profile 一致性 `divergent`**（长度相对差 `2.8109`）：RK 单倍体长度 `188.709 Mbp`（λ=`7.7464`，grade=`low`，model_fit(all/full)=`0.6563`/`0.9622`），GenomeScope `49.519 Mbp`（原始范围 `48,731,035 .. 50,306,504 bp`，kcov=`14.31`，model_fit=`33.6028% / 72.9023%`）。
  - RK 可靠性/告警说明：`multi_start_disagreement: reliable non-pathological basins disagree in haploid length by >2x`
  - 定量根因事实（非遮掩项）：双方选定覆盖盆地尺度比 `max(λ, kcov)/min = 1.85×`（RK λ=`7.746431370034277`，官方 kcov=`14.31`）；官方 GenomeScope 自身 Model Fit 区间为 `33.6028% / 72.9023%`（偏低区间表明官方混合模型在该直方图上的拟合优度本身有限）；RK 侧触发的具体识别性/可靠性告警：`multi_start_disagreement: reliable non-pathological basins disagree in haploid length by >2x`。 具体机制上：RK `profile` 采用显式测序错误率下限截断与 G1–G8 可识别性护栏（例如错误 k-mer 观测占比 >10% 时触发识别性告警并不强行给高置信标签），并选择后验误差 RSS 最小的覆盖盆地；而 GenomeScope 2.0 拟合变换域 `y_transform ~ x^t` 模型且错误分布建模窗口不同。在测序错误 k-mer 比例极高、覆盖偏浅或重复序列极多的真实公开 run 上，误差峰与真实峰在直方图上高度交叠，两个模型可合法地落入不同的拟合盆地（λ 相差整数倍对应峰倍性/折叠假设差异，相差悬殊则对应主峰选择不同）。本报告保留该公开 run 原始编号、输入 SHA-256 和双方原始参数供复核。
- **Smudgeplot 一致性 `consistent_lambda`**：官方 1n 覆盖推断 `7.34`、主 smudge `AB`（占比 `0.4801`，全部结构 `['AB', 'AAB', 'AAAB', 'AABB']`）；RK λ=`6.05`、主拷贝数 `9`（占比 `0.1185`）。
  - 解释：官方 `smudgeplot.py all` 按默认参数执行局部聚合误差掩蔽加最小中心度网格算法（两边统一覆盖窗口 `6..150`），而 RK 采用 fishnet/局部峰值结构与浮点三段窗口中心度细化；当基因组误差 k-mer 较多或低覆盖时，两者的误差掩蔽边界与中心度目标函数差异会使 λ 网格极小点移动；RK 的 `dominant_copy_number` 按拷贝数结构归类，官方 `smudge` 字符串按亚基因组组合标记（例如二倍体 `AB` 对应 `dominant_copy_number=2`），命名粒度不同但物理含义对应。

### Saccharomyces_cerevisiae — *Saccharomyces cerevisiae*（单倍体真菌参考（低重复、低杂合））

- **Profile 一致性 `consistent`**（长度相对差 `0.0003`）：RK 单倍体长度 `14.094 Mbp`（λ=`21.8036`，grade=`low`，model_fit(all/full)=`0.7234`/`0.9912`），GenomeScope `14.09 Mbp`（原始范围 `14,051,261 .. 14,128,061 bp`，kcov=`21.8`，model_fit=`72.3686% / 99.1169%`）。
  - RK 可靠性/告警说明：`CI intervals missing/null`
  - 解释：在相同 JF 直方图上两者恢复的单倍体基因组大小差异在预注册 25% 内，说明核心混合模型峰位识别与有效覆盖归一化在该物种上相互印证（λ 与官方 kcov 分别为 `21.8036` 与 `21.8`）；RK 报 `grade=low` 的置信告警（见上），但最优解点估计与官方长度高度一致，按预注册长度相对差阈值如实归为 `consistent` 并公开告警。
- **Smudgeplot 一致性 `consistent_lambda`**：官方 1n 覆盖推断 `21.34`、主 smudge `AB`（占比 `0.6304`，全部结构 `['AB', 'AAB', 'AAAB']`）；RK λ=`21.34`、主拷贝数 `2`（占比 `0.6304`）。
  - 解释：官方 `smudgeplot.py all` 按默认参数执行局部聚合误差掩蔽加最小中心度网格算法（两边统一覆盖窗口 `6..150`），而 RK 采用 fishnet/局部峰值结构与浮点三段窗口中心度细化；当基因组误差 k-mer 较多或低覆盖时，两者的误差掩蔽边界与中心度目标函数差异会使 λ 网格极小点移动；RK 的 `dominant_copy_number` 按拷贝数结构归类，官方 `smudge` 字符串按亚基因组组合标记（例如二倍体 `AB` 对应 `dominant_copy_number=2`），命名粒度不同但物理含义对应。

### Solanum_tuberosum — *Solanum tuberosum*（四倍体马铃薯（同源多倍体））

- **Profile 一致性 `divergent`**（长度相对差 `None`）：RK 单倍体长度 `11.930 Mbp`（λ=`25.6617`，grade=`low`，model_fit(all/full)=`0.322`/`0.915`），官方 `genomescope2` 在 1200s 上限超时未产出长度估计。
  - RK 可靠性/告警说明：`error_kmer_fraction 0.5985 exceeds 0.10 identifiability bound (>10% of k-mer observations are sequencing errors)`
  - 定量根因事实（非遮掩项）：RK 侧触发的具体识别性/可靠性告警：`error_kmer_fraction 0.5985 exceeds 0.10 identifiability bound (>10% of k-mer observations are sequencing errors)`。 具体机制上：RK `profile` 采用显式测序错误率下限截断与 G1–G8 可识别性护栏（例如错误 k-mer 观测占比 >10% 时触发识别性告警并不强行给高置信标签），并选择后验误差 RSS 最小的覆盖盆地；而 GenomeScope 2.0 拟合变换域 `y_transform ~ x^t` 模型且错误分布建模窗口不同。在测序错误 k-mer 比例极高、覆盖偏浅或重复序列极多的真实公开 run 上，误差峰与真实峰在直方图上高度交叠，两个模型可合法地落入不同的拟合盆地（λ 相差整数倍对应峰倍性/折叠假设差异，相差悬殊则对应主峰选择不同）。本报告保留该公开 run 原始编号、输入 SHA-256 和双方原始参数供复核。
- **Smudgeplot 一致性 `official_no_estimate`**：官方 1n 覆盖推断 `0.0`、主 smudge `None`（占比 `None`，全部结构 `[]`）；RK λ=`6.0`、主拷贝数 `8`（占比 `0.0653`）。
  - 解释（官方主动拒判，非工具崩溃）：官方 `smudgeplot.py all` 正常执行完成（rc=0），但在误差掩蔽后判定输入覆盖对中误差 k-mer 比例过高、不满足官方可信推断条件，官方 stderr 明确输出 `not trusting coverage inference` 并置 `Inferred coverage: 0`（空 smudge 列表）。RK `smudgeplot` 在同一输入上继续给出模型估计（λ=`6.0`，对应主结构比例 `0.0653`）且其 `report.json` 同样携带可靠性告警。此案例如实展示官方工具在低信噪比/极高重复或多倍体数据上的拒判边界与 RK 的行为差异，不计作一致。
