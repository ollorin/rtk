#!/bin/bash
# Test suite for rtk-rewrite.sh
# Feeds mock JSON through the hook and verifies the rewritten commands.
#
# Usage: bash ~/.claude/hooks/test-rtk-rewrite.sh

HOOK="${HOOK:-$HOME/.claude/hooks/rtk-rewrite.sh}"
PASS=0
FAIL=0
TOTAL=0

# Colors
GREEN='\033[32m'
RED='\033[31m'
DIM='\033[2m'
RESET='\033[0m'

test_rewrite() {
  local description="$1"
  local input_cmd="$2"
  local expected_cmd="$3"  # empty string = expect no rewrite
  TOTAL=$((TOTAL + 1))

  local input_json
  input_json=$(jq -n --arg cmd "$input_cmd" '{"tool_name":"Bash","tool_input":{"command":$cmd}}')
  local output
  output=$(echo "$input_json" | bash "$HOOK" 2>/dev/null) || true

  if [ -z "$expected_cmd" ]; then
    # Expect no rewrite (hook exits 0 with no output)
    if [ -z "$output" ]; then
      printf "  ${GREEN}PASS${RESET} %s ${DIM}→ (no rewrite)${RESET}\n" "$description"
      PASS=$((PASS + 1))
    else
      local actual
      actual=$(echo "$output" | jq -r '.hookSpecificOutput.updatedInput.command // empty')
      printf "  ${RED}FAIL${RESET} %s\n" "$description"
      printf "       expected: (no rewrite)\n"
      printf "       actual:   %s\n" "$actual"
      FAIL=$((FAIL + 1))
    fi
  else
    local actual
    actual=$(echo "$output" | jq -r '.hookSpecificOutput.updatedInput.command // empty' 2>/dev/null)
    if [ "$actual" = "$expected_cmd" ]; then
      printf "  ${GREEN}PASS${RESET} %s ${DIM}→ %s${RESET}\n" "$description" "$actual"
      PASS=$((PASS + 1))
    else
      printf "  ${RED}FAIL${RESET} %s\n" "$description"
      printf "       expected: %s\n" "$expected_cmd"
      printf "       actual:   %s\n" "$actual"
      FAIL=$((FAIL + 1))
    fi
  fi
}

echo "============================================"
echo "  RTK Rewrite Hook Test Suite"
echo "============================================"
echo ""

# ---- SECTION 1: Existing patterns (regression tests) ----
echo "--- Existing patterns (regression) ---"
test_rewrite "git status" \
  "git status" \
  "rtk git status"

test_rewrite "git log --oneline -10" \
  "git log --oneline -10" \
  "rtk git log --oneline -10"

test_rewrite "git diff HEAD" \
  "git diff HEAD" \
  "rtk git diff HEAD"

test_rewrite "git show abc123" \
  "git show abc123" \
  "rtk git show abc123"

test_rewrite "git add ." \
  "git add ." \
  "rtk git add ."

test_rewrite "gh pr list" \
  "gh pr list" \
  "rtk gh pr list"

test_rewrite "npx playwright test" \
  "npx playwright test" \
  "rtk playwright test"

test_rewrite "ls -la" \
  "ls -la" \
  "rtk ls -la"

test_rewrite "curl -s https://example.com" \
  "curl -s https://example.com" \
  "rtk curl -s https://example.com"

test_rewrite "cat package.json" \
  "cat package.json" \
  "rtk read package.json"

test_rewrite "grep -rn pattern src/" \
  "grep -rn pattern src/" \
  "rtk grep -rn pattern src/"

test_rewrite "rg pattern src/" \
  "rg pattern src/" \
  "rtk grep pattern src/"

test_rewrite "cargo test" \
  "cargo test" \
  "rtk cargo test"

test_rewrite "npx prisma migrate" \
  "npx prisma migrate" \
  "rtk prisma migrate"

echo ""

# ---- SECTION 2: Env var prefix handling (THE BIG FIX) ----
echo "--- Env var prefix handling (new) ---"
test_rewrite "env + playwright" \
  "TEST_SESSION_ID=2 npx playwright test --config=foo" \
  "TEST_SESSION_ID=2 rtk playwright test --config=foo"

test_rewrite "env + git status" \
  "GIT_PAGER=cat git status" \
  "GIT_PAGER=cat rtk git status"

test_rewrite "env + git log" \
  "GIT_PAGER=cat git log --oneline -10" \
  "GIT_PAGER=cat rtk git log --oneline -10"

test_rewrite "multi env + vitest" \
  "NODE_ENV=test CI=1 npx vitest run" \
  "NODE_ENV=test CI=1 rtk vitest run"

test_rewrite "env + ls" \
  "LANG=C ls -la" \
  "LANG=C rtk ls -la"

test_rewrite "env + npm run" \
  "NODE_ENV=test npm run test:e2e" \
  "NODE_ENV=test rtk npm test:e2e"

test_rewrite "env + docker compose" \
  "COMPOSE_PROJECT_NAME=test docker compose up -d" \
  "COMPOSE_PROJECT_NAME=test rtk docker compose up -d"

echo ""

# ---- SECTION 3: New patterns ----
echo "--- New patterns ---"
test_rewrite "npm run test:e2e" \
  "npm run test:e2e" \
  "rtk npm test:e2e"

test_rewrite "npm run build" \
  "npm run build" \
  "rtk npm build"

test_rewrite "npm test" \
  "npm test" \
  "rtk npm test"

test_rewrite "vue-tsc -b" \
  "vue-tsc -b" \
  "rtk tsc -b"

test_rewrite "npx vue-tsc --noEmit" \
  "npx vue-tsc --noEmit" \
  "rtk tsc --noEmit"

test_rewrite "docker compose up -d" \
  "docker compose up -d" \
  "rtk docker compose up -d"

test_rewrite "docker compose logs postgrest" \
  "docker compose logs postgrest" \
  "rtk docker compose logs postgrest"

test_rewrite "docker compose down" \
  "docker compose down" \
  "rtk docker compose down"

test_rewrite "docker run --rm postgres" \
  "docker run --rm postgres" \
  "rtk docker run --rm postgres"

test_rewrite "docker exec -it db psql" \
  "docker exec -it db psql" \
  "rtk docker exec -it db psql"

test_rewrite "find with -name (not rewritten: rtk find can't express -name)" \
  "find . -name '*.ts'" \
  ""

test_rewrite "find with -maxdepth (not rewritten: would break as rtk find -m/--max)" \
  "find . -maxdepth 2 -name '*.ts'" \
  ""

test_rewrite "find with -type (not rewritten: rtk find's -t means something different)" \
  "find . -type f" \
  ""

test_rewrite "find with -exec (not rewritten: no rtk find equivalent)" \
  "find . -name '*.log' -exec rm {} \\;" \
  ""

test_rewrite "find bare path (still rewritten: safe, no unsupported flags)" \
  "find ." \
  "rtk find ."

test_rewrite "tree src/" \
  "tree src/" \
  "rtk tree src/"

test_rewrite "wget file" \
  "wget https://example.com/file" \
  "rtk wget https://example.com/file"

test_rewrite "gh api repos/owner/repo" \
  "gh api repos/owner/repo" \
  "rtk gh api repos/owner/repo"

test_rewrite "gh release list" \
  "gh release list" \
  "rtk gh release list"

test_rewrite "kubectl describe pod foo" \
  "kubectl describe pod foo" \
  "rtk kubectl describe pod foo"

test_rewrite "kubectl apply -f deploy.yaml" \
  "kubectl apply -f deploy.yaml" \
  "rtk kubectl apply -f deploy.yaml"

echo ""

# ---- SECTION: head -> rtk read ----
echo "--- head -> rtk read ---"
test_rewrite "head -N file" \
  "head -20 src/main.rs" \
  'rtk read "src/main.rs" --max-lines 20'

test_rewrite "head --lines=N file" \
  "head --lines=15 src/main.rs" \
  'rtk read "src/main.rs" --max-lines 15'

test_rewrite "head -N file with glob/regex metacharacters in path (must not misfire)" \
  "head -5 src/file[1]-report*.txt" \
  'rtk read "src/file[1]-report*.txt" --max-lines 5'

test_rewrite "head -N file with spaces in path (must stay one argument)" \
  "head -3 src/my notes.txt" \
  'rtk read "src/my notes.txt" --max-lines 3'

test_rewrite "head with no line count (not rewritten: no explicit -N/--lines=N)" \
  "head src/main.rs" \
  ""

echo ""

# ---- SECTION: New git commands ----
echo "--- New git commands ---"
test_rewrite "git checkout feature" \
  "git checkout feature-branch" \
  "rtk git checkout feature-branch"

test_rewrite "git merge main" \
  "git merge main" \
  "rtk git merge main"

test_rewrite "git rebase main" \
  "git rebase main" \
  "rtk git rebase main"

test_rewrite "git reset HEAD~1" \
  "git reset HEAD~1" \
  "rtk git reset HEAD~1"

test_rewrite "git tag v1.0.0" \
  "git tag v1.0.0" \
  "rtk git tag v1.0.0"

test_rewrite "git remote -v" \
  "git remote -v" \
  "rtk git remote -v"

echo ""

# ---- SECTION: Deno tooling ----
echo "--- Deno tooling ---"
test_rewrite "deno test" \
  "deno test" \
  "rtk deno test"

test_rewrite "deno lint" \
  "deno lint" \
  "rtk deno lint"

test_rewrite "deno check mod.ts" \
  "deno check mod.ts" \
  "rtk deno check mod.ts"

test_rewrite "deno task build" \
  "deno task build" \
  "rtk deno task build"

test_rewrite "deno run server.ts" \
  "deno run server.ts" \
  "rtk deno run server.ts"

test_rewrite "deno test with stderr" \
  "deno test 2>&1" \
  "rtk deno test 2>&1"

echo ""

# ---- SECTION: Nx monorepo ----
echo "--- Nx monorepo ---"
test_rewrite "npx nx build api" \
  "npx nx build api" \
  "rtk nx build api"

test_rewrite "nx run api:test" \
  "nx run api:test" \
  "rtk nx run api:test"

echo ""

# ---- SECTION: Supabase CLI ----
echo "--- Supabase CLI ---"
test_rewrite "supabase start" \
  "supabase start" \
  "rtk supabase start"

test_rewrite "supabase db push" \
  "supabase db push" \
  "rtk supabase db push"

test_rewrite "supabase functions serve" \
  "supabase functions serve" \
  "rtk supabase functions serve"

test_rewrite "supabase with stderr" \
  "supabase status 2>&1" \
  "rtk supabase status 2>&1"

echo ""

# ---- SECTION: Smart skip patterns ----
echo "--- Smart skip patterns ---"
test_rewrite "cat redirect (skip)" \
  "cat > file.txt" \
  ""

test_rewrite "cat append redirect (skip)" \
  "cat >> file.txt" \
  ""

test_rewrite "variable assignment (skip)" \
  'OUTPUT=$(git status)' \
  ""

echo ""

# ---- SECTION 4: Vitest edge case (fixed double "run" bug) ----
echo "--- Vitest run dedup ---"
test_rewrite "vitest (no args)" \
  "vitest" \
  "rtk vitest run"

test_rewrite "vitest run (no double run)" \
  "vitest run" \
  "rtk vitest run"

test_rewrite "vitest run --reporter" \
  "vitest run --reporter=verbose" \
  "rtk vitest run --reporter=verbose"

test_rewrite "npx vitest run" \
  "npx vitest run" \
  "rtk vitest run"

test_rewrite "pnpm vitest run --coverage" \
  "pnpm vitest run --coverage" \
  "rtk vitest run --coverage"

echo ""

# ---- SECTION 5: Should NOT rewrite ----
echo "--- Should NOT rewrite ---"
test_rewrite "already rtk" \
  "rtk git status" \
  ""

test_rewrite "heredoc" \
  "cat <<'EOF'
hello
EOF" \
  ""

test_rewrite "echo (no pattern)" \
  "echo hello world" \
  ""

test_rewrite "cd (no pattern)" \
  "cd /tmp" \
  ""

test_rewrite "mkdir (no pattern)" \
  "mkdir -p foo/bar" \
  ""

test_rewrite "python3 (no pattern)" \
  "python3 script.py" \
  ""

test_rewrite "node (no pattern)" \
  "node -e 'console.log(1)'" \
  ""

echo ""

# ---- SUMMARY ----
echo "============================================"
if [ $FAIL -eq 0 ]; then
  printf "  ${GREEN}ALL $TOTAL TESTS PASSED${RESET}\n"
else
  printf "  ${RED}$FAIL FAILED${RESET} / $TOTAL total ($PASS passed)\n"
fi
echo "============================================"

exit $FAIL
