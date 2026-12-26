# Manifest of the reproducibility kit: the store sweep of issue 850 (2026-12-26)

**What the tree holds.** This directory tracks three files: `README.md`, the report of the sweep as it was delivered on 2026-12-26, and this manifest with `MANIFEST.json`. The other 77 files of the kit (57 logs, 19 scripts, the screenshot) are not in the tree, by the owner's decision of 2026-12-26: the logs alone are 2,138 lines and the scripts 1,644, more than a pull request reviews, and 15 scripts are Python. They are kept in one archive that belongs with [issue 850](https://github.com/axisrow/BeamCraft/issues/850); when this manifest was written, that archive was not published there yet, so the listing further down is the only public record of them. `README.md` and `MANIFEST.json` are byte-identical to the entries of the archive. This file differs from the archive's copy (SHA-256 `eec4356c0cb08e9cd7987285e0607a0e1ad03a3a646a588de4edd1edcff6311b`) in this paragraph and in Exclusions only: every table and listing below is the same.

The report keeps the wording of the day it was written ("no repository file changed, no PR", and its own Files section) because its SHA-256 is pinned here and in `MANIFEST.json`. Its script list names 17 of the 19 scripts; `layerblob.py` and `usdprims.py` are listed below only.

**How the kit was staged.** The copies of the kit carry personal paths and session identifiers replaced; nothing else was changed, shortened or removed. The paths in the listings are those of the kit's layout, under this directory, by the precedent of `docs/visual-bug-evidence-2026-11-04/`.

| Kind | Files | Bytes | Lines |
|---|---|---|---|
| log | 57 | 1,446,286 | 2,138 |
| report | 1 | 22,471 | 300 |
| screenshot | 1 | 78,974 | 0 |
| script | 19 | 73,993 | 1,644 |
| total | 78 | 1,621,724 | 4,082 |

Of the scripts, 15 are Python (1,528 lines) and 4 are shell (116 lines). The report and the logs alone are 2,438 lines.

## Redactions applied to the staged copies

| What | Files | Replacements | Replacement |
|---|---|---|---|
| absolute scratch path | 41 | 93 | `<scratch>` |
| absolute worktree path | 2 | 15 | `<worktree>` |
| internal session id | 2 | 2 | `<session>` |

## What the scan found after normalisation

- Secrets, keys, private keys, bearer credentials, credential words, email addresses, IPv4 addresses, personal paths, owner names, Cyrillic text, forbidden vendors: none.
- `axisrow/BeamCraft` in the first line of the report: the name of this repository.
- `"token": "vs1-<64 hex>"` (18 occurrences in the run logs): the content digest of an exported view (`export-view` reply), not a credential.
- The screenshot: a headless `screenshot-view` of the synthetic fixture (twelve rows of beams and cap plates); PNG chunks IHDR, IDAT, IEND only, no text or EXIF chunk.
- The run logs carry `uptime` lines of the machine (uptime, user count, load): kept, they are the load record of the timings.
- Element, project, operation and revision ids are synthetic UUIDv7 values minted by `id-new` for the fixtures.

## Exclusions

- The whole kit but the report: the 57 logs, the 19 scripts and the screenshot (77 files) are not tracked. Their names, sizes, line counts and SHA-256 are listed below; the files themselves are in the archive of issue 850.
- The 15 Python scripts could not be tracked in any case: `.github/workflows/no-python.yml` fails any pull request that tracks a `.py` file ("New Python is an owner decision only").
- The orchestrator's own files of the artifact directory (`.versions/`, 84 files, and three `report-*.md` notes) are not part of the kit.
- The stores, the exported views and the five IFC files were never part of the kit (see the Files section of the report).

## SHA-256 of the staged files

```
05b23a54e4244508cbbdbeb09fe96536435b1cf58a05a2b1c52e6c484bb9f86b  docs/store-sweep-evidence-2026-12-26/README.md  (22,471 B, 300 lines)
a704e5ad51d102b95c4f964934c70d46b283ad00925cfc0c3dab05f702b6ced9  docs/store-sweep-evidence-2026-12-26/logs/bank-0.jsonl  (1,369 B, 8 lines)
562f03325e96b2a7c8675f388e44f1fa0947b8beb4d355edaaac2fade0730676  docs/store-sweep-evidence-2026-12-26/logs/bank-1.jsonl  (1,368 B, 8 lines)
12502bb35292d0fd5625a2fb9f8ae4cda3ae64f0df91f9e769b57929be602267  docs/store-sweep-evidence-2026-12-26/logs/bank-2.jsonl  (1,370 B, 8 lines)
b036249c3d265eb5d3dd622ac73d43f7441358e74046fde0bb8b1ff8309e51b8  docs/store-sweep-evidence-2026-12-26/logs/bank-3.jsonl  (1,369 B, 8 lines)
dd7f3caa3deb2fcfa351d843c430ead67ef65c4743869169c0fe2425ffbad97c  docs/store-sweep-evidence-2026-12-26/logs/bank-4.jsonl  (1,370 B, 8 lines)
57ed0c8b98f59c91a5c35fecefd1af583ca757666b206190a1967f28c8c763cc  docs/store-sweep-evidence-2026-12-26/logs/bank-L1.jsonl  (2,893 B, 17 lines)
b82db3fe71c9e7580487eda786700e35bce661b24c4fddb43ab6cfd15f3766a1  docs/store-sweep-evidence-2026-12-26/logs/bank-L2.jsonl  (7,143 B, 42 lines)
38d06e9f12f9f7d423b8a2c00d03b68396939e87d16f5d1930333e60384118af  docs/store-sweep-evidence-2026-12-26/logs/bank-M1.jsonl  (2,896 B, 17 lines)
e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  docs/store-sweep-evidence-2026-12-26/logs/build-S0.jsonl  (0 B, 0 lines)
7329154ab97baac73706c712fd8c9fb2f784ede0b9aad17e76c2d6c60cc9b1e9  docs/store-sweep-evidence-2026-12-26/logs/build-cal.jsonl  (86,848 B, 449 lines)
619a6580ca3b4cef74a622e1e04c7ef65659c627e8f12f343fdc08cae551f9ad  docs/store-sweep-evidence-2026-12-26/logs/build-dist.log  (8,302 B, 242 lines)
6c49abb8cab74a3bdbc966893d26e4be6c1c7fdd03520d4047c02546622f3d23  docs/store-sweep-evidence-2026-12-26/logs/check-c1.jsonl  (1,187 B, 6 lines)
6a91c07170116af44aba27dc46ed565c645db0cd79fc94a112b3c273dc8c84fe  docs/store-sweep-evidence-2026-12-26/logs/check-c2.jsonl  (833 B, 4 lines)
f58b738bd542cafd2a7c715ab4965e34b6582feee8b95da1296e16fa62cbe1a5  docs/store-sweep-evidence-2026-12-26/logs/connect-B.jsonl  (72,653 B, 21 lines)
36e3b42ac66f6d4e6c58bb9e829a0528ff3f91db29510504e08bd25dbee964d1  docs/store-sweep-evidence-2026-12-26/logs/cut-A.jsonl  (15,875 B, 27 lines)
b58ed8c890c2bf41098c62d0656cb02f1069254242d478e4ebe1560418cb1116  docs/store-sweep-evidence-2026-12-26/logs/determinism.jsonl  (378 B, 2 lines)
ae84ef7155eb4f66534930209c0f4abb2a218d34df418390ddbf46b1f2bb48b2  docs/store-sweep-evidence-2026-12-26/logs/imports.jsonl  (2,638 B, 15 lines)
c778cd719cf7399615a36453a04c79fdecaf55184d4ba05094de0cfb6993ccd2  docs/store-sweep-evidence-2026-12-26/logs/pages-A-at-5052.jsonl  (282 B, 2 lines)
94272e5216eba1dea3efb575713cd9edba2cee346b52a533dcdee686c558cd34  docs/store-sweep-evidence-2026-12-26/logs/pages-A.jsonl  (18,602 B, 103 lines)
0e837bd3cc2210bbe62578572b07adf8a8d7f092aa4cd8ad882c1cfbc3108292  docs/store-sweep-evidence-2026-12-26/logs/pilot.jsonl  (18,930 B, 106 lines)
286b26f4303dff3e59eb3d1ff7e45737ad8384f394ee3f176c5b3d5521b9babd  docs/store-sweep-evidence-2026-12-26/logs/probe-L1-create-plate.jsonl  (1,490 B, 8 lines)
cdab79e9ed5938f71b973fd63d7924fecaf86104811cfba3af1a077c57f18059  docs/store-sweep-evidence-2026-12-26/logs/probe-L2-create-plate.jsonl  (1,494 B, 8 lines)
699d3fded96836a0bd06b0d5a6e754a7cc41e3aff43eaa2892f356f41a57f274  docs/store-sweep-evidence-2026-12-26/logs/probe-M1-create-member.jsonl  (1,504 B, 8 lines)
ede3572c04748295daabfee3f50eb324d86449f6316d6816f4a5d2fa339ba049  docs/store-sweep-evidence-2026-12-26/logs/reads-A-final.jsonl  (2,154 B, 12 lines)
08db1d99c4ed323d6b75fbdd4735eb963f7103f5728e6e700955cfd75946fe57  docs/store-sweep-evidence-2026-12-26/logs/reads-A.jsonl  (580,995 B, 12 lines)
8af0662da3a8e62b5db6bf9154d9f503867efefb26b36255d43294555fc57be5  docs/store-sweep-evidence-2026-12-26/logs/reads-S0.jsonl  (292,019 B, 12 lines)
ac15eb06ced8f9c69e3a2099e0cb6cbd7360023b9c6bd2a3f4e55927dfbb70f6  docs/store-sweep-evidence-2026-12-26/logs/reads-cal.jsonl  (128,955 B, 12 lines)
305dc881fff06b908bd186ea7ee257027010630951f13c72469e4e901f564944  docs/store-sweep-evidence-2026-12-26/logs/rows-A.jsonl  (27,346 B, 146 lines)
e7cff413022c4bc9400509e345b628348b1bcf6e65f0eda3299cb088619a99e5  docs/store-sweep-evidence-2026-12-26/logs/rows-Pg.jsonl  (11,570 B, 61 lines)
625a2d3a25ac239f006ac2138599b130fb5ea6ff6b16cf95613dc7d70b67f538  docs/store-sweep-evidence-2026-12-26/logs/rows-S0.jsonl  (3,970 B, 21 lines)
b24f16428fdee7ec67f74eda6d959f415b9a2b7b4a486228f8e82e2bcc4fa738  docs/store-sweep-evidence-2026-12-26/logs/rows-S1.jsonl  (3,959 B, 21 lines)
4c2fcf589c9556bab8cbb7bfcaef262ba617de5e1e67e8f65aceb50ae88eff72  docs/store-sweep-evidence-2026-12-26/logs/rows-S2.jsonl  (3,962 B, 21 lines)
ef8d8ccc8ef03e799a43064b66bee6119ae2ef81987aa9c1b1576ff8cd4793c6  docs/store-sweep-evidence-2026-12-26/logs/rows-S3.jsonl  (3,961 B, 21 lines)
26a1b433474d784f9a12b0d25899c6f7c90b175f9c18b3531bac61aae2348860  docs/store-sweep-evidence-2026-12-26/logs/rows-S4.jsonl  (3,966 B, 21 lines)
9d99978f1478f11aeb3c4df3a8697968a12517abf97ad0fe20e0551f627c05cf  docs/store-sweep-evidence-2026-12-26/logs/rows-S5.jsonl  (3,980 B, 21 lines)
462ab5f2b196d9f9fb49bcc8098b93e56e808186ab8bc6d99c0b55c1fc5a1829  docs/store-sweep-evidence-2026-12-26/logs/run-A1.log  (188 B, 6 lines)
9d0f508fe297595ad6946a89931694375349d83d73fe10ad2ee7c155f1bc25c8  docs/store-sweep-evidence-2026-12-26/logs/run-A2.log  (247 B, 8 lines)
dba1da0ce7bbc39a8dc8b418ec7335484755fd8a6aada71a2d4eba1320c2aa49  docs/store-sweep-evidence-2026-12-26/logs/run-A3.log  (2,325 B, 58 lines)
fccb2bd08170f3156a3dc2e5e57cfa28976a1e13052aaf7a4752c470910a1e23  docs/store-sweep-evidence-2026-12-26/logs/run-C.log  (5,216 B, 52 lines)
6750467cbb24728679183a81d6b477e80573381c3175145d9a3556199ee8c8ab  docs/store-sweep-evidence-2026-12-26/logs/run-D.log  (12,755 B, 58 lines)
608d7d9d1c806e59d38a12d864eecb9090c1e32a5aeffb24079771167e819344  docs/store-sweep-evidence-2026-12-26/logs/run-M.log  (19,432 B, 99 lines)
fae9a562cb533730f5fd64a32eacb17c089911390a33239e8821dc3659dce6fc  docs/store-sweep-evidence-2026-12-26/logs/samples-A.jsonl  (27,721 B, 132 lines)
0ae6e9d096c505867aa131a5e4a03bafe4077765f15a2643cf9779f9a4bd30d3  docs/store-sweep-evidence-2026-12-26/logs/samples-T.jsonl  (6,989 B, 34 lines)
ad0f148553195784c7898978bb71dfaa57b452526e68c8deb05befaa64e7c6dc  docs/store-sweep-evidence-2026-12-26/logs/samples-T2.jsonl  (6,991 B, 34 lines)
74e572f5cd60b867ef7b2a5d73dcbf5fd9a26caa3c09d45108d5e34edda3e0e5  docs/store-sweep-evidence-2026-12-26/logs/summary-A.jsonl  (1,717 B, 10 lines)
cc144805b48f12d6b177048ab8a9b50c46b5d3354a8b463331bca2b9e20af3c9  docs/store-sweep-evidence-2026-12-26/logs/tiny-X.jsonl  (8,556 B, 44 lines)
30b478062825419b294196fa12dbf5bdc68b4425297b8c426c7a24b6426c79a3  docs/store-sweep-evidence-2026-12-26/logs/tiny-X0.jsonl  (1,681 B, 9 lines)
d02414729c36cf517c4716930d402fa9294a7aa3965f7dc36212953e482eca7b  docs/store-sweep-evidence-2026-12-26/logs/tiny-X1.jsonl  (1,678 B, 9 lines)
fc5b6c630cefd63146fd49dcd292ed7909459475775f3c311cf1a046d17faf8c  docs/store-sweep-evidence-2026-12-26/logs/tiny-X2.jsonl  (1,679 B, 9 lines)
6f9b73187935d908be116d36039995301ce165e4429a9a5b85e1a048e3ae5364  docs/store-sweep-evidence-2026-12-26/logs/tiny-X3.jsonl  (1,681 B, 9 lines)
d10382278b69280d5185bb729f718c6f1512a644162b3295c76e1816bf25b95f  docs/store-sweep-evidence-2026-12-26/logs/tiny-X4.jsonl  (1,682 B, 9 lines)
6508bce953e60b16544a8605e5fa0699a09dde9cf1f93ab53533e4f3d7e72433  docs/store-sweep-evidence-2026-12-26/logs/tiny-X5.jsonl  (1,680 B, 9 lines)
e108256619a77fd9a9384342a5e86b0deba574c3cbf579c3bdd7b39322a41406  docs/store-sweep-evidence-2026-12-26/logs/trybolt.jsonl  (1,757 B, 15 lines)
477ce0dca3386ef9ec8ca7fcbb61bcb2f7c2cc81684ed4d47a2230f5b7a0cb37  docs/store-sweep-evidence-2026-12-26/logs/views-A.jsonl  (4,679 B, 8 lines)
9a58c83a89827ea41bf52d93b1282cc01e4f8ef890c58291dee76a57484c3e6e  docs/store-sweep-evidence-2026-12-26/logs/views-B.jsonl  (13,072 B, 16 lines)
decb993d981dd15f31b44102410a8c5c5ba46aeb62992aa813e8048d099d40ec  docs/store-sweep-evidence-2026-12-26/logs/views-S0.jsonl  (2,316 B, 4 lines)
a6f0a008f94c6995000e17b7940a82b2e22f24f8adc04f9a373de12564eee3ee  docs/store-sweep-evidence-2026-12-26/logs/views-X.jsonl  (4,613 B, 8 lines)
3cead3af1dfc2026b6e4a7cb5f1642e92611615b7c053025d895f10a8a03a274  docs/store-sweep-evidence-2026-12-26/scripts/analyze.py  (6,484 B, 131 lines)
384b1a9eca3fad3ec58675881338d9c9b56cab71248c1691fc67d3a369508856  docs/store-sweep-evidence-2026-12-26/scripts/bc850.py  (29,517 B, 685 lines)
71818de026033c762f5f8e8792e047c593047c54fbebbd44071f929ff96727a1  docs/store-sweep-evidence-2026-12-26/scripts/chain1.sh  (1,059 B, 25 lines)
1aadc8374c02cd6d957f8be9740ac357f80e5876dee1297a5bd20f683dfa70b2  docs/store-sweep-evidence-2026-12-26/scripts/chain2.sh  (1,212 B, 31 lines)
8b6b26bfed2e12702e87c01d7cc8d70c691bcef535aa21d2959d7951d06bbceb  docs/store-sweep-evidence-2026-12-26/scripts/chain3.sh  (1,260 B, 30 lines)
e89639dde548f00f2fa7c3e7bbe410199b5abc98fdd502a0389d0e87950634aa  docs/store-sweep-evidence-2026-12-26/scripts/chain4.sh  (1,116 B, 30 lines)
ef1b89766ecf12ed886abb26c6a9e16ebccbd1a9a038146e4e25ae21eb9bd2c2  docs/store-sweep-evidence-2026-12-26/scripts/cost.py  (4,175 B, 100 lines)
c96c5946de08870a4a65ef70f6394e704a8e182854579978de0dd73e0409120f  docs/store-sweep-evidence-2026-12-26/scripts/cutprobe.py  (657 B, 14 lines)
a2c163e025c6517b554e91805e586438188e1f10ddfcdb985c2ea430403ac5cd  docs/store-sweep-evidence-2026-12-26/scripts/cutprobe2.py  (1,166 B, 21 lines)
01d3fe3151c0e56057e9e55e4296bd0b7aa9373842a0b53a9cbfe10f225df8ae  docs/store-sweep-evidence-2026-12-26/scripts/cutprobe3.py  (1,643 B, 31 lines)
7e37b85b07307fb523b47a3cc99c6fb395daaf8467d38950c43b678f0ccbfcb7  docs/store-sweep-evidence-2026-12-26/scripts/layerblob.py  (759 B, 23 lines)
83aa381b86411ccb5212d41b558cbbf8c517ea4232aacee7223a196c802684b8  docs/store-sweep-evidence-2026-12-26/scripts/lines.py  (900 B, 24 lines)
1ffc9aa7b7cfc55f60fcc237b419ffc00d09908c6457ded56fbc56b1c1e6e458  docs/store-sweep-evidence-2026-12-26/scripts/measures.py  (16,213 B, 300 lines)
03bb0a7aaf200e6d0d52e7094af5fc8da88c4a3f55eb6d93255af9a7c720ae4e  docs/store-sweep-evidence-2026-12-26/scripts/procs.py  (900 B, 25 lines)
5c61a534de9dbe54a88ba840ec0952496fc21150e1c2f48160c3cc486fa38040  docs/store-sweep-evidence-2026-12-26/scripts/replysize.py  (1,606 B, 37 lines)
1c024c50e861c8e206b3613828493f418ace5ba0ec75d2daba0947f60c860ad0  docs/store-sweep-evidence-2026-12-26/scripts/revs.py  (1,551 B, 38 lines)
c66b168154de758e3a3ed6c78b2a278ccc7acc2ec40bec76e3cb3251b01c3f59  docs/store-sweep-evidence-2026-12-26/scripts/trybolt.py  (1,381 B, 31 lines)
673f3c48e30b7bbc2b8aace81b498a21ad1e7e577c95020f99fef6bcc3bca644  docs/store-sweep-evidence-2026-12-26/scripts/usdprims.py  (543 B, 19 lines)
38e3e581d75a62118904ff0e121d1b0593de7a75086f09fbd71881abced46c6b  docs/store-sweep-evidence-2026-12-26/scripts/usdstat.py  (1,851 B, 49 lines)
f3ca422cc77ecabb30504ea86b33bdfd45e848546ccb6a1f9433d2c74452cc8e  docs/store-sweep-evidence-2026-12-26/store-A-screenshot.png  (78,974 B, 0 lines)
```

Set digest: `957520971796dd32bf1f2d780e880c009fa936a952d0088e6b606458d8529191` (SHA-256 over the sorted `sha256  path` lines).
