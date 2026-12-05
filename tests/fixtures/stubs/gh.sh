#!/bin/sh
dir='@DIR@'
{ for arg in "$@"; do printf '%s\n' "$arg"; done; printf '%s\n' '--end--'; } >> "$dir/calls"
verb="$1-$2"
if [ -e "$dir/fail-$verb" ]; then
  echo "HTTP 404: Not Found" >&2
  exit 1
fi
case "$verb" in
  pr-list) if [ -e "$dir/open" ]; then cat "$dir/open"; fi ;;
  pr-create) printf '%s\n' '@URL@' > "$dir/open"; printf '%s\n' '@URL@' ;;
  pr-edit) printf '%s\n' "$3" ;;
  pr-view) printf '%s forkctl/proposal/main\n' "$(git ls-remote origin refs/heads/forkctl/proposal/main | cut -f1)" ;;
  *) echo "unexpected gh $*" >&2; exit 2 ;;
esac
