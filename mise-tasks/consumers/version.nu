#!/usr/bin/env nu
#MISE description="Resolve the release the consumer check installs"
# A finished Self-release run names when it started and ended, and the check
# takes the newest release published between the two. A dispatch names a
# version, or none for the latest release (prereleases included).

def write-output [entries: record] {
  let out = ($env.GITHUB_OUTPUT? | default "")
  if ($out | is-not-empty) {
    let lines = (
      $entries
      | transpose key value
      | each {|row| $"($row.key)=($row.value)" }
      | str join "\n"
    )
    $"($lines)\n" | save --append $out
  }
}

def main [] {
  let started_at = ($env.RUN_STARTED_AT? | default "")
  let updated_at = ($env.RUN_UPDATED_AT? | default "")
  let version_input = ($env.VERSION_INPUT? | default "")

  let tag = if ($started_at | is-not-empty) {
    let releases = (
      ^gh release list --exclude-drafts --limit 20 --json tagName,publishedAt
      | from json
      | where {|r| $r.publishedAt >= $started_at and $r.publishedAt <= $updated_at }
      | sort-by publishedAt
    )
    if ($releases | is-empty) {
      print $"✔ no release was published from ($started_at) to ($updated_at), so there is nothing to check"
      write-output { tag: "" }
      return
    }
    $releases | last | get tagName
  } else if ($version_input | is-not-empty) {
    $"v($version_input | str trim --left --char 'v')"
  } else {
    let releases = (^gh release list --exclude-drafts --limit 1 --json tagName | from json)
    if ($releases | is-empty) {
      error make --unspanned { msg: "✘ the repository has no published release" }
    }
    $releases | first | get tagName
  }

  let meta = (^gh release view $tag --json isDraft | from json)
  if $meta.isDraft {
    error make --unspanned { msg: $"✘ ($tag) is not a published release" }
  }

  let version = ($tag | str trim --left --char 'v')
  write-output { tag: $tag, version: $version }
  print ({ tag: $tag, version: $version } | to json --raw)
}
