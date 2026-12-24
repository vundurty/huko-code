#!/bin/bash
# Seeds chats for screenshots: chat-only "chatm" and developer "devm"
# (password m6-password-123), each with a finished chat. Left in place.
set -u
C="curl -sk --resolve code.localhost:443:127.0.0.1"
H='content-type: application/json'
J=/tmp/jar-s6o; M=/tmp/jar-s6c; D=/tmp/jar-s6d; rm -f $J $M $D
api() { $C -b $J "https://code.localhost/api$1"; }
post() { local b=${2:-}; [ -n "$b" ] || b='{}'; $C -b $J -H "$H" -X "${3:-POST}" -d "$b" "https://code.localhost/api$1"; }
$C -c $J -H "$H" -d '{"username":"owner","password":"test-password-123"}' https://code.localhost/api/login >/dev/null
person() {
  local role old token
  role=$(api /roles | jq -r --arg b "$2" '.roles[] | select(.builtin == $b) | .id')
  old=$(api /people | jq -r --arg u "$1" '.people[] | select(.username == $u) | .id')
  [ -n "$old" ] && post /people/$old '' DELETE >/dev/null
  token=$(post /invites "{\"name\":\"$4\",\"role_id\":$role,\"projects\":[1]}" | jq -r .token)
  $C -c $3 -H "$H" -d "{\"token\":\"$token\",\"name\":\"$4\",\"username\":\"$1\",\"password\":\"m6-password-123\"}" https://code.localhost/api/join >/dev/null
  $C -c $3 -H "$H" -d "{\"username\":\"$1\",\"password\":\"m6-password-123\"}" https://code.localhost/api/login >/dev/null
  api /people | jq -r --arg u "$1" '.people[] | select(.username == $u) | .id'
}
post /projects/1/preview '{"command":"npm install --no-audit --no-fund && npm run dev -- --port 3000 --host","port":3000}' PUT >/dev/null
CM=$(person chatm chat-only $M "Priya (freelancer)"); DV=$(person devm developer $D "Dev Rao")
post /projects/1/access "{\"subject\":\"user:$DV\",\"rules\":{\"/\":\"Edit\",\"src/\":\"Edit\"}}" PUT >/dev/null
post /projects/1/access "{\"subject\":\"user:$CM\",\"rules\":{\"/\":\"Edit\",\"src/\":\"Edit\",\"server/\":\"Hidden\"}}" PUT >/dev/null
turn() { # jar, path, message
  local r; r=$($C -b $1 -H "$H" -d "$(jq -n --arg m "$3" '{message:$m}')" "https://code.localhost/api$2"); echo "$r" >&2
  echo "$r" | jq -r '.id // empty'
}
waitc() { for i in $(seq 1 150); do $C -b $1 "https://code.localhost/api/chats/$2" | jq -e '.busy == false' >/dev/null && return; sleep 2; done; }
A=$(turn $M /projects/1/chats "Sort the items on the page alphabetically"); waitc $M $A
B=$(turn $M /projects/1/chats "The add button is tiny on my phone. Make it bigger, and show how many items are on the list in the heading."); waitc $M $B
turn $M /chats/$B/messages "Can the count turn green when every item is ticked off?" >/dev/null; waitc $M $B
X=$(turn $D /projects/1/chats "Add a dark mode that follows the device setting"); waitc $D $X
echo "chatm chats $A $B, devm chat $X"
