/**
 * xCAD Verification Harness Extension for Pi.
 *
 * Bridges Pi's extension lifecycle to xCAD's shared verification engine in `.verify/`:
 * 1. `before_agent_start`: Injects `.agents/rules/*.md` (`always_on` inline + `glob` index)
 *    into a structured `xcad_rules` prompt section for prompt-cache stability.
 * 2. `tool_call`: Enforces `.verify/commit_gate.mjs` (`PreToolUse` locked-file guard,
 *    `main` branch commit/push guard, `--no-verify` guard, and commit evidence/trailer check)
 *    across `bash`, `powershell`, `write`, and `edit` (normalizing Pi `@`, `~`, `file://`,
 *    Windows shell paths, and symlinks so locked paths cannot be aliased).
 * 3. `agent_before_settle`: Enforces `.verify/stop_gate.mjs` (`Stop` gate), automatically
 *    continuing the turn when uncommitted workspace changes lack a fresh `VERDICT: PASS`
 *    in `.verify/evidence.md` (with 3-attempt `NEEDS-HUMAN.md` escalation).
 */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import type {
  AgentBeforeSettleEvent,
  BeforeAgentStartEvent,
  BoundaryResult,
  ExtensionAPI,
  ExtensionContext,
  ToolCallEvent,
  ToolCallEventResult,
} from "@earendil-works/pi-coding-agent";
import { evaluateCommitGate, normalizeForCompare } from "../../.verify/commit_gate.mjs";
import { evaluateStopGate } from "../../.verify/stop_gate.mjs";
import { toPosixPath } from "../../.verify/triggers.mjs";

const DEFAULT_REPO_ROOT = path.resolve(import.meta.dirname, "..", "..");
const UNICODE_SPACES = /[\u00A0\u2000-\u200A\u202F\u205F\u3000]/g;

interface ParsedWorkspaceRule {
  relPath: string;
  trigger: string;
  description: string;
  globs: string;
  body: string;
}

/**
 * Resolves `targetPath` following symlinks on the target itself or its deepest existing
 * ancestor directory (so not-yet-created `write` targets inside symlinked folders still
 * resolve to their canonical repository path).
 */
export function canonicalizeTargetOrAncestor(targetPath: string): string {
  const resolved = path.resolve(targetPath);
  try {
    return fs.realpathSync.native(resolved);
  } catch {
    // Walk up until an existing ancestor is found, canonicalize it, then re-append tail segments
  }

  const tailSegments: string[] = [];
  let current = resolved;
  while (true) {
    const parent = path.dirname(current);
    if (parent === current) {
      return resolved;
    }
    tailSegments.push(path.basename(current));
    current = parent;
    try {
      const realAncestor = fs.realpathSync.native(current);
      tailSegments.reverse();
      return path.join(realAncestor, ...tailSegments);
    } catch {
      // Keep climbing
    }
  }
}

function normalizeWindowsShellPath(filePath: string): string {
  if (!filePath.startsWith("/") || filePath.startsWith("//") || filePath.includes("\\")) {
    return filePath;
  }
  const match = filePath.match(/^\/(?:mnt\/|cygdrive\/)?([a-z])(?:\/(.*))?$/i);
  if (!match) {
    return filePath;
  }
  const suffix = match[2]?.replaceAll("/", "\\");
  return `${match[1].toUpperCase()}:\\${suffix ?? ""}`;
}

/**
 * Mirrors Pi's built-in `resolveToCwd` path normalization (`UNICODE_SPACES`, leading `@`,
 * Windows `/c/...` & `/mnt/c/...`, `~` homedir, and `file://` URLs) plus symlink resolution.
 */
export function resolvePiToolTargetPath(rawInput: string, baseDir: string): string {
  if (!rawInput) return "";
  let normalized = rawInput.replace(UNICODE_SPACES, " ");
  if (normalized.startsWith("@")) {
    normalized = normalized.slice(1);
  }
  if (process.platform === "win32") {
    normalized = normalizeWindowsShellPath(normalized);
  }
  const home = os.homedir();
  if (normalized === "~") {
    normalized = home;
  } else if (
    normalized.startsWith("~/") ||
    (process.platform === "win32" && normalized.startsWith("~\\"))
  ) {
    normalized = path.join(home, normalized.slice(2));
  } else if (/^file:\/\//i.test(normalized)) {
    try {
      normalized = fileURLToPath(normalized);
    } catch {
      // Keep raw input if malformed file:// URL; tool execution will reject it as well
      return normalized;
    }
  }

  const abs = path.isAbsolute(normalized)
    ? path.resolve(normalized)
    : path.resolve(baseDir, normalized);
  return canonicalizeTargetOrAncestor(abs);
}

function isWithinDirectory(rootDir: string, targetPath: string | undefined): boolean {
  if (!targetPath) return false;
  const rel = path.relative(
    normalizeForCompare(canonicalizeTargetOrAncestor(rootDir)),
    normalizeForCompare(canonicalizeTargetOrAncestor(targetPath)),
  );
  return rel === "" || (!rel.startsWith("..") && !path.isAbsolute(rel));
}

function unquoteYamlScalar(raw: string): string {
  const trimmed = raw.trim();
  if (
    (trimmed.startsWith('"') && trimmed.endsWith('"')) ||
    (trimmed.startsWith("'") && trimmed.endsWith("'"))
  ) {
    return trimmed.slice(1, -1).trim();
  }
  return trimmed;
}

export function parseRuleMarkdown(relPath: string, rawText: string): ParsedWorkspaceRule {
  const cleaned = rawText.replace(/^\uFEFF/, "");
  const fmMatch = cleaned.match(/^---[ \t]*\r?\n([\s\S]*?)\r?\n---[ \t]*(?:\r?\n|$)/);
  if (!fmMatch) {
    return {
      relPath,
      trigger: "always_on",
      description: "",
      globs: "",
      body: cleaned.trim(),
    };
  }

  const meta: Record<string, string> = {};
  let activeListKey: string | null = null;
  const listValues: Record<string, string[]> = {};

  for (const line of fmMatch[1].split(/\r?\n/)) {
    const listItem = line.match(/^[ \t]+-[ \t]+(.+)$/);
    if (listItem && activeListKey) {
      const val = unquoteYamlScalar(listItem[1]);
      if (val) {
        listValues[activeListKey] = listValues[activeListKey] || [];
        listValues[activeListKey].push(val);
      }
      continue;
    }

    const kv = line.match(/^([A-Za-z0-9_-]+):[ \t]*(.*)$/);
    if (kv) {
      const key = kv[1].toLowerCase();
      const rawVal = kv[2].trim();
      if (!rawVal) {
        activeListKey = key;
      } else {
        activeListKey = null;
        meta[key] = unquoteYamlScalar(rawVal);
      }
    } else if (line.trim()) {
      activeListKey = null;
    }
  }

  for (const [key, items] of Object.entries(listValues)) {
    if (!meta[key] && items.length > 0) {
      meta[key] = items.join(", ");
    }
  }

  return {
    relPath,
    trigger: (meta.trigger || "always_on").toLowerCase(),
    description: meta.description || "",
    globs: meta.globs || meta.paths || "",
    body: cleaned.slice(fmMatch[0].length).trim(),
  };
}

function collectRuleFiles(
  rulesRootReal: string,
  currentDir: string,
  baseRel: string,
  visitedDirs: Set<string>,
): string[] {
  const found: string[] = [];
  let entries: fs.Dirent[] = [];
  try {
    entries = fs.readdirSync(currentDir, { withFileTypes: true });
  } catch {
    return found;
  }

  for (const entry of entries) {
    if (entry.name.startsWith(".")) continue;
    const fullPath = path.join(currentDir, entry.name);
    let realTarget = "";
    try {
      realTarget = fs.realpathSync.native(fullPath);
    } catch {
      continue;
    }
    if (!isWithinDirectory(rulesRootReal, realTarget)) {
      continue;
    }

    const relPosix = baseRel ? `${baseRel}/${entry.name}` : entry.name;
    let stat: fs.Stats;
    try {
      stat = fs.statSync(realTarget);
    } catch {
      continue;
    }
    if (stat.isDirectory()) {
      const normDir = normalizeForCompare(realTarget);
      if (visitedDirs.has(normDir)) {
        continue;
      }
      visitedDirs.add(normDir);
      found.push(...collectRuleFiles(rulesRootReal, realTarget, relPosix, visitedDirs));
    } else if (stat.isFile() && entry.name.endsWith(".md")) {
      found.push(relPosix);
    }
  }

  return found.sort();
}

export function buildWorkspaceRulesSection(repoRoot: string): string | null {
  const canonicalRepo = canonicalizeTargetOrAncestor(repoRoot);
  const rulesDir = path.join(canonicalRepo, ".agents", "rules");
  if (!fs.existsSync(rulesDir)) return null;

  let rulesRootReal = "";
  try {
    rulesRootReal = fs.realpathSync.native(rulesDir);
  } catch {
    return null;
  }
  if (!isWithinDirectory(canonicalRepo, rulesRootReal)) {
    return null;
  }

  const visitedDirs = new Set<string>([normalizeForCompare(rulesRootReal)]);
  const relFiles = collectRuleFiles(rulesRootReal, rulesRootReal, "", visitedDirs);
  if (relFiles.length === 0) return null;

  const alwaysOn: ParsedWorkspaceRule[] = [];
  const scoped: ParsedWorkspaceRule[] = [];

  for (const rel of relFiles) {
    const abs = path.join(rulesRootReal, rel);
    let raw = "";
    try {
      raw = fs.readFileSync(abs, "utf8");
    } catch {
      continue;
    }
    const parsed = parseRuleMarkdown(toPosixPath(path.posix.join(".agents/rules", rel)), raw);
    if (parsed.trigger === "always_on") {
      alwaysOn.push(parsed);
    } else if (parsed.trigger !== "manual") {
      scoped.push(parsed);
    }
  }

  if (alwaysOn.length === 0 && scoped.length === 0) {
    return null;
  }

  const parts: string[] = [];
  for (const rule of alwaysOn) {
    parts.push(`### Always-On Rule (${rule.relPath})\n\n${rule.body}`);
  }

  if (scoped.length > 0) {
    const bullets = scoped.map((rule) => {
      const scopeTag = rule.globs ? ` (globs: \`${rule.globs}\`)` : "";
      const descTag = rule.description ? ` — ${rule.description}` : "";
      return `- \`${rule.relPath}\`${scopeTag}${descTag}`;
    });
    parts.push(
      [
        "### Scoped Domain Rules (`.agents/rules/`)",
        "",
        "Before modifying files matching a scoped rule's globs, load the corresponding rule file with `read`:",
        ...bullets,
      ].join("\n"),
    );
  }

  return parts.join("\n\n");
}

function getConversationId(ctx: Pick<ExtensionContext, "sessionManager">): string {
  try {
    const id = ctx.sessionManager?.getSessionId?.();
    if (typeof id === "string" && id.trim()) {
      return id.trim();
    }
  } catch {
    // Fall back to default session identifier
  }
  return "pi-default";
}

function mapPiToolCallToGatePayload(
  event: Pick<ToolCallEvent, "toolName" | "input">,
  ctx: Pick<ExtensionContext, "cwd" | "sessionManager">,
  canonicalRepoRoot: string,
): Record<string, unknown> | null {
  const input = (event.input ?? {}) as Record<string, unknown>;
  const conversationId = getConversationId(ctx);
  const cwd = ctx.cwd ? canonicalizeTargetOrAncestor(ctx.cwd) : canonicalRepoRoot;

  if (event.toolName === "bash" || event.toolName === "powershell") {
    return {
      conversationId,
      cwd,
      shellDialect: event.toolName === "powershell" ? "powershell" : "posix",
      toolCall: {
        name: "run_command",
        input: {
          CommandLine: typeof input.command === "string" ? input.command : "",
        },
      },
    };
  }

  if (event.toolName === "write" || event.toolName === "edit") {
    const rawPath = typeof input.path === "string" ? input.path : "";
    const resolvedPath = resolvePiToolTargetPath(rawPath, cwd);
    return {
      conversationId,
      cwd,
      toolCall: {
        name: event.toolName === "write" ? "write_file" : "edit_file",
        input: {
          Path: resolvedPath,
        },
      },
    };
  }

  return null;
}

export function createXcadPiHarness(repoRoot: string = DEFAULT_REPO_ROOT) {
  const canonicalRepoRoot = canonicalizeTargetOrAncestor(repoRoot);

  return function xcadPiHarness(pi: ExtensionAPI): void {
    pi.on("before_agent_start", async (event: BeforeAgentStartEvent, ctx: ExtensionContext) => {
      const trusted =
        typeof ctx.isProjectTrusted === "function" ? ctx.isProjectTrusted() : true;
      if (!trusted || !isWithinDirectory(canonicalRepoRoot, ctx.cwd)) {
        return undefined;
      }

      const sectionText = buildWorkspaceRulesSection(canonicalRepoRoot);
      if (!sectionText) {
        return undefined;
      }

      if (event.systemPromptOptions?.sections) {
        event.systemPromptOptions.sections.xcad_rules = sectionText;
        return undefined;
      }

      return {
        systemPrompt: `${event.systemPrompt}\n\n<xcad_rules>\n${sectionText}\n</xcad_rules>`,
      };
    });

    pi.on(
      "tool_call",
      async (
        event: ToolCallEvent,
        ctx: ExtensionContext,
      ): Promise<ToolCallEventResult | undefined> => {
        const payload = mapPiToolCallToGatePayload(event, ctx, canonicalRepoRoot);
        if (!payload) {
          return undefined;
        }

        const result = evaluateCommitGate(payload, canonicalRepoRoot) as {
          decision?: string;
          reason?: string;
        };
        if (result.decision === "deny") {
          const reason = result.reason || "Blocked by xCAD verification gate.";
          if (ctx.hasUI) {
            ctx.ui.notify(reason, "warning");
          }
          return { block: true, reason };
        }

        return undefined;
      },
    );

    pi.on(
      "agent_before_settle",
      async (
        event: AgentBeforeSettleEvent,
        ctx: ExtensionContext,
      ): Promise<BoundaryResult | undefined> => {
        if (!isWithinDirectory(canonicalRepoRoot, ctx.cwd)) {
          return undefined;
        }
        if (event.outcome !== "completed") {
          return undefined;
        }
        if (event.continue || event.context.pendingMessages.length > 0) {
          return undefined;
        }

        const result = evaluateStopGate(
          {
            conversationId: getConversationId(ctx),
            terminationReason: "NO_TOOL_CALL",
            fullyIdle: true,
          },
          canonicalRepoRoot,
        ) as { decision?: string; reason?: string };

        if (result.decision === "continue") {
          const reason =
            result.reason ||
            "Not done: no fresh VERDICT: PASS in .verify/evidence.md. Use the verify skill, fix what fails, then finish.";
          if (ctx.hasUI) {
            ctx.ui.notify(reason, "warning");
          }
          return {
            entries: [
              ...event.entries,
              {
                type: "custom_message",
                customType: "xcad-verify-stop-gate",
                content: reason,
                display: true,
              },
            ],
            continue: true,
          };
        }

        return undefined;
      },
    );
  };
}

export default createXcadPiHarness();
