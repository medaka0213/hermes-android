# CLAUDE.md — このリポジトリでの作業ルール

エージェント（Claude Code / Hermes など）がこのリポジトリで PR を出し、レビューを受け、マージするまでのルール。
特に「レビュー待ち」で止まらないことを目的にする。リポジトリは `medaka0213/hermes-android`、GitHub は `gh`、`GH_CONFIG_DIR="$HOME/.config/gh"` を付けて実行する。

## 1. 大原則

- **「待機」は、待つツール呼び出しが実際に動いている間だけ使う。** 待っていないのに「待機しています」と書かない。返信を終えた時点で、何も待っていない。
- **返信（ターン）を終えて待たない。** ターンを終えたあと動くのは、あらかじめ起動したバックグラウンドの処理だけで、それが起こすのは完了通知だけ。再依頼や修正は誰もしない。
- **「レビューが来ない」は終了の理由にならない。** 来ない理由を調べる（§3）。調べずに「できることはありません」「あなたの操作が必要です」と書かない。
- 待つ時間は、レビュー待ちの標準の流れ（§2）で消化する。期限が決まっているときは、その時刻までに終えられる手を選ぶ。

## 2. レビューの標準の流れ

レビュアーは 2 つ。**Codex を先に、主に使う。** CodeRabbit は 1 時間に 1 回しか動かない。

1. 作業ブランチを push し、CI を走らせる。
2. PR に `@codex review` とコメントする（新しい head ごとに 1 回）。
3. 返事が来るまで **ブロックして待つ**（§4）。Codex は通常 1〜4 分で返す。
4. 指摘が付いたら、有効なものを直し、テストを足し、push し、手順 2 に戻る。最新の head に指摘がなくなるまで繰り返す。間違った指摘には、スレッドに理由を返す。
5. CodeRabbit は、head ごとに最大 1 回 `@coderabbitai review` で依頼する（§3）。Codex の依頼とは別のコメントにする。
6. マージ条件（§5）を満たしたらマージする。

### Codex の返事の見分け方

返事は `chatgpt-codex-connector[bot]` が付ける。**必ず「最新の head」のものかを `Reviewed commit` で確かめる。**

| 状態 | 見え方 |
|---|---|
| 着手 | 依頼コメントに `eyes` の反応 |
| 指摘あり | PR レビュー（`COMMENTED`）と、`P1` / `P2` バッジ付きのインラインコメント |
| 指摘なし | **PR のコメント**（レビューではない）。本文は `Codex Review: Didn't find any major issues.` と `**Reviewed commit:** <SHA>` |
| セキュリティ | 別のコメント `Codex Security Review ... No security issues were found`（これも `Reviewed commit` を持つ） |

👍 の反応を待たない。指摘なしはコメントで来る。

```sh
# 指摘（PR レビューとインライン）。コメントやレビューが多い PR では 2 ページ目以降に最新の返事が来るので、一覧は必ず --paginate で取る
gh api --paginate repos/medaka0213/hermes-android/pulls/$PR/reviews  --jq '.[]|select(.user.login=="chatgpt-codex-connector[bot]")|"\(.state) \(.commit_id[0:8]) \(.submitted_at)"'
gh api --paginate repos/medaka0213/hermes-android/pulls/$PR/comments --jq '.[]|select(.user.login=="chatgpt-codex-connector[bot]")|"\(.path):\(.line) \(.commit_id[0:8])"'
# 指摘なし・セキュリティ（PR のコメント）
gh api --paginate repos/medaka0213/hermes-android/issues/$PR/comments --jq '.[]|select(.user.login=="chatgpt-codex-connector[bot]")|"\(.created_at) \(.body[0:90]|gsub("\n";" "))"'
```

## 3. CodeRabbit のレート制限

- 許容量は **1 時間に 1 レビュー**（7 日間の利用回数で決まる。2026-12-19 の時点で 73 回で、1 時間に 1 回だった）。使い切ると、PR のコメントと `CodeRabbit` チェック（結論 `NEUTRAL`、タイトル `Review rate limited`）に
  `Next included review available in N minutes.` と出る。
- **制限中の依頼は、解除後に自動では実行されない。** 解除後に `@coderabbitai review` を **もう一度** 投稿しない限り、レビューは永久に来ない。「レビュー待ち」で止まる原因は、ほとんどこれ。
- 解除の目安は、**最後にレビューを使った依頼の時刻 + 60 分**。制限メッセージの `N minutes` からも逆算できる。
  その時刻まで §4 の方法でブロックして待ち、時刻になったら **1 回だけ** 再依頼する。早すぎる依頼は許容量を減らすだけで何も進まない。
- **CodeRabbit の返事を待つ間、Codex の流れを止めない。** 制限中なら、CodeRabbit を待たずに §5 へ進む。
- 指摘は小さなものが毎回新しく出ることがあり、1 周に 1 時間かかる。CodeRabbit だけを頼りに期限を見積もらない。
- `strict: true` のため、先に別の PR がマージされると残りの PR は main の取り込みが要り、承認も取り直しになる（`dismiss_stale_reviews`）。マージの順番を決めて、複数の PR を CodeRabbit で同時には回さない。

## 4. 待ち方

- **ツール呼び出しの中で、ループしてブロックする。** 1 回の呼び出しは最大 540〜570 秒、20〜30 秒おきに確認する。終わらなければ、続けてもう 1 回呼ぶ。
  ```sh
  end=$((SECONDS+540))
  while [ $SECONDS -lt $end ]; do
    # ここで gh api を叩いて、期待する状態になったら break
    sleep 20
  done
  ```
- **特定の時刻まで待つとき**（制限の解除など）も同じ。`date -u` と目標時刻を比べるループで、残りを表示して終わる。
- バックグラウンドで待つ（`gh event listen`、`terminal(background=true)`）のは補助にする。それだけに頼らない。イベントは「何かが起きたとき」にしか来ず、依頼していないレビューのイベントは永久に来ない。
- 待っている間も、使える時間で直せるもの（指摘の修正、テスト、次の PR の準備）を進める。
- 経過を報告するときは、**次に何が起きるか**を時刻（UTC と JST）付きで書く。「待機しています」だけで終えない。

## 5. マージ条件

通常の条件（`main` は保護されている）: 必須チェック `Tests, lint and trial APK`、`CodeRabbit`、`CodeRabbit approval`、コードオーナーのレビュー、会話の解決、`strict`、管理者にも適用。

**リポジトリ所有者の指示（2026-12-20）: CodeRabbit がレート制限中は、Codex の確認を代わりにして、強制マージしてよい。** 条件は次のすべて。

1. CI が **最新の head** で成功している。必須は `Tests, lint and trial APK`。`Desktop tests and release build`（ubuntu / windows）は `desktop/**` かそのワークフローを変えた PR にだけ走る（`.github/workflows/desktop.yml` の `paths`）ので、走っている PR では成功していること、走っていない PR（文書だけの変更など）では求めない。
2. Codex のコードレビューが、**最新の head** に対して指摘なし（`Reviewed commit` が head と一致）。
3. Codex のセキュリティレビューも、最新の head に対して指摘なし。
4. CodeRabbit が、(a) レート制限中である（最新の head の `CodeRabbit` チェックが `Review rate limited`）、または (b) すでに最新の head を承認している。(a) でも (b) でもないときは、この例外は使えない。返事が来ない理由を調べ（§3）、30 分たっても来なければ、調べた内容を添えて所有者に知らせる。
5. 自分が直した指摘のスレッドは、返信して解決してある。

手順（管理者の強制マージ。`enforce_admins` は **マージの間だけ** 外し、必ず戻す）:

```sh
repo=medaka0213/hermes-android
gh api repos/$repo/branches/main/protection > "$TMPDIR/protection-before.json"   # 退避
trap 'gh api -X POST repos/$repo/branches/main/protection/enforce_admins' EXIT  # 必ず戻す
gh api -X DELETE repos/$repo/branches/main/protection/enforce_admins
gh pr comment $PR --repo $repo --body "リポジトリ所有者の指示により、CodeRabbit のレート制限中は Codex の確認を代わりにして強制マージします。Codex は <head> に指摘なし、CI も成功。"
gh pr merge $PR --repo $repo --admin --squash --match-head-commit <head の完全な SHA>
```

マージの後に、保護設定が前と同じことを確かめる（`gh api .../protection` を退避したものと比べる）。main の CI が成功することも確かめる。

**この例外でやってはいけないこと**
- Codex に指摘が残っているものを、強制マージする。
- ブランチ保護の設定を、恒久的に変える（必須チェックの削除、承認人数の変更など）。
- `.github/workflows/`、`.github/CODEOWNERS`、`.coderabbit.yaml` の変更を、この方法でマージする。CODEOWNERS のとおり、別の作成者の PR とオーナーのレビューが要る。
- 最新の head ではない古いコミットへの確認で、マージする。`--match-head-commit` を必ず付ける。

## 6. 複数のエージェント・作業ツリー

- PR ごとに、専用の `git worktree` を使う（`~/.hermes/cache/scratch/wt-<名前>`）。1 つの作業ツリーを、複数のエージェントが同時に触らない。
- 他の人（または別のセッション）が使っているかもしれない作業ツリーでは、`git reset --hard`、`git clean`、`git checkout -- .` を使わない。先に `git status`、`ps`、ブランチの最新コミットで、作業中でないかを確かめる。未コミットの変更があれば、それは誰かの作業中のもの。
- `pkill -f <パターン>` は、自分のコマンド行にも一致して自分を止める。PID を調べて止める。
- 作業を引き継ぐときは、先に PR の状態（head、レビュー、コメント、起動中のプロセス）を調べる。前の担当が何を依頼済みかを確かめてから、同じ依頼を重ねない（CodeRabbit の許容量を消費する）。
- サブエージェントに任せた PR は、その間は自分で同じブランチを触らない。終わったら `git`/`gh` で結果を確かめる（サブエージェントの報告は自己申告）。

## 7. 報告

- 完了と言ってよいのは、PR が `MERGED` になり、main の CI が成功したとき。それまでは「マージ前」と書く。
- 実機確認は、実際に端末で見たものだけを「確認した」と書く。確認していない項目は、そう書く。
- 起動したままのプロセス（QA 用 Gateway、`adb reverse`、スタブ）は、使い終わったら止めるか、残したことを書く。
