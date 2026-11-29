<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from "vue";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { save } from "@tauri-apps/plugin-dialog";
import { writeTextFile } from "@tauri-apps/plugin-fs";
import CatalogCombo from "./components/CatalogCombo.vue";
import CustomSelect from "./components/CustomSelect.vue";
import EffectEditor from "./components/EffectEditor.vue";
import InfoTip from "./components/InfoTip.vue";
import ItemPickerModal from "./components/ItemPickerModal.vue";
import AiPanel from "./components/AiPanel.vue";
import DeployPanel from "./components/DeployPanel.vue";
import DebugCommandButton from "./components/DebugCommandButton.vue";
import NumberInput from "./components/NumberInput.vue";
import RichTextEditor from "./components/RichTextEditor.vue";
import AuthModal from "./components/AuthModal.vue";
import NoticeModal from "./components/NoticeModal.vue";
import PlazaPanel from "./components/PlazaPanel.vue";
import AdminPanel from "./components/AdminPanel.vue";
import DatapackPanel from "./components/DatapackPanel.vue";
import SettingsModal from "./components/SettingsModal.vue";
import { getClarity, installLiquidGlass, setClarity } from "./logic/glass";
import { useMorphPopup } from "./logic/morphPopup";
import { installFullscreen } from "./logic/fullscreen";
import { playIntro } from "./logic/intro";
import { maybeSendSession, reportError } from "./logic/telemetry";
import { DISPLAY_VERSION } from "./logic/version";
import type { Operations } from "./logic/operations";
// 背景里那盏灯。放 src/assets 而不是 public：走 Vite 的资源管线会带内容哈希，
// 换图之后不会因为浏览器缓存显示旧的。
import lanternUrl from "./assets/soul-lantern.png";
import {
  auth,
  authModalMode,
  authModalOpen,
  authModalOrigin,
  gated as authGated,
  openAuth,
  pendingAiSwitch,
  pendingNotices,
  recheckAuth,
  refreshAuth,
} from "./logic/auth";
import {
  CORRECT_FOR_DROPS,
  ITEM_LOCK_MODES,
  LIMIT_TYPES,
  OPERATIONS,
  RARITIES,
  SLOTS,
  VERSIONS,
} from "./data/catalog";
import {
  buildGiveCommand,
  createDefaultForm,
  fmtNumber,
  mapCatalog,
  matches,
  isJava121LegacyFamily,
  isJava1205Family,
  isJava1212Family,
  getModernProfile,
  normalizeForm,
  NewerTemplateError,
  pairText,
  parseStoredForm,
  serializeForm,
  type AttributeRow,
  type BlockLimitRow,
  type EnchantRow,
  type GiveForm,
  type ToolRuleRow,
} from "./logic/builder";
import { getItemCatalog, getBlockCatalog, getEnchantmentCatalog, getAttributeCatalog, unsupportedItemMessage } from "./logic/catalogs";
import "./style.css";

interface SelectOption {
  label: string;
  value: string;
  description?: string;
}

const autosaveKey = "give-generator-pyside-autosave";
const animationKey = "give-generator-animation";

// ---------------- 使用须知（EULA）：必须同意才能进入软件 ----------------
// 版本号写进 key 里——以后条款有实质性修改，把这个数字改大，老用户会被
// 重新要求同意一遍，而不是永远沿用当初点过的那次同意。
// v2：加了账号体系之后要收手机号，按《个人信息保护法》必须单独告知并取得同意。
// 只改文案不改这个数字的话，已经点过同意的老用户永远看不到新条款，那份告知等于没做。
// v4：加了贡献者计划（第七节）；测试阶段不开放充值，第四节跟着改了。
const EULA_VERSION = "4";
const eulaKey = `give-generator-eula-accepted-v${EULA_VERSION}`;
const eulaAccepted = ref(localStorage.getItem(eulaKey) === "true");
const eulaScrolledToEnd = ref(false);
const eulaTextEl = ref<HTMLElement | null>(null);

function checkEulaScrolled() {
  const el = eulaTextEl.value;
  if (!el) return;
  // 容差 8px：字体渲染/滚动条误差，卡在最后几像素不该拦着用户点不了同意。
  if (el.scrollHeight - el.scrollTop - el.clientHeight < 8) eulaScrolledToEnd.value = true;
}

// ---------------- 贡献者计划：EULA 里先选，登录后生效 ----------------
//
// EULA 在登录之前，而等级和奖励是记在账号上的，所以这里只把选择存在本地，
// 登录后（下面那个 watch）再去服务端生效。只会「升」不会「降」：换了个已经是
// 高级贡献者的账号登录，不该因为这台电脑上当初选了「贡献者」就把它降下来。
const CONTRIBUTOR_PENDING_KEY = "soul-lantern-contributor-pending";
const eulaContributor = ref(0);
/** 选了贡献者之后点同意，先弹一次确认（第二重确认就是这一步）。 */
const eulaConfirming = ref(false);
const EULA_LEVEL_NAMES = ["不贡献", "贡献者", "高级贡献者"];

function readPendingContributor(): number {
  try {
    return Number(localStorage.getItem(CONTRIBUTOR_PENDING_KEY) ?? 0) || 0;
  } catch {
    return 0;
  }
}

function onEulaAgree() {
  if (eulaContributor.value > 0 && !eulaConfirming.value) {
    eulaConfirming.value = true;
    return;
  }
  try {
    if (eulaContributor.value > 0) localStorage.setItem(CONTRIBUTOR_PENDING_KEY, String(eulaContributor.value));
    else localStorage.removeItem(CONTRIBUTOR_PENDING_KEY);
  } catch {
    // 存不下就当没选，设置页里还能再选
  }
  acceptEula();
}

let applyingPending = false;
watch(
  () => [auth.value.loggedIn, auth.value.contributorLevel] as const,
  async ([loggedIn, level]) => {
    if (!loggedIn) return;
    const pending = readPendingContributor();
    if (pending > level && !applyingPending) {
      applyingPending = true;
      try {
        const v = await invoke<{ level: number; delta: number }>("contributor_set", { level: pending, dryRun: false });
        localStorage.removeItem(CONTRIBUTOR_PENDING_KEY);
        await refreshAuth();
        showToast(
          `已成为${EULA_LEVEL_NAMES[v.level]}${v.delta > 0 ? `，获得 ${v.delta} 灵魂币` : ""}，谢谢！`,
          3500,
        );
      } catch {
        // 下次登录态刷新时再试
      } finally {
        applyingPending = false;
      }
      return;
    }
    if (pending && pending <= level) localStorage.removeItem(CONTRIBUTOR_PENDING_KEY);
    maybeSendSession();
  },
  { immediate: true },
);

// ---------------- 设置 ----------------
const settingsOpen = ref(false);
const settingsBtnEl = ref<HTMLElement | null>(null);

// ---------------- 有新版本 ----------------
//
// 服务端 .env 里配 LATEST_CLIENT / LATEST_DISPLAY /
// DOWNLOAD_URL，比自己新就在顶部提示一条（只提醒不拦截——拦截是 MIN_CLIENT 的事）。
// 同一个版本关掉之后不再提示，出了更新的版本才再提示。
interface UpdateInfo {
  canInstall: boolean,
  version: string;
  display: string;
  url: string;
}
const UPDATE_DISMISS_KEY = "soul-lantern-update-dismissed";
const update = ref<UpdateInfo | null>(null);
const operations = ref<Operations | null>(null);
const updateProgress = ref<string | null>(null);
let refreshTimer: number | undefined;

async function refreshOperations() {
  if (!isTauri()) return;
  try {
    operations.value = await invoke<Operations | null>("auth_operations");
  } catch {
    // Retain the last configuration during a transient network failure.
  }
}

async function installUpdate() {
  if (updateProgress.value !== null) return;
  updateProgress.value = "检查更新…";
  try {
    const { check } = await import("@tauri-apps/plugin-updater");
    const next = await check();
    if (!next) {
      showToast("暂时没有可安装的更新，请查看发布页。", 6000);
      return;
    }
    localStorage.setItem(autosaveKey, serializeForm(form));
    let downloaded = 0;
    let total = 0;
    await next.downloadAndInstall((event) => {
      if (event.event === "Started") {
        total = event.data.contentLength ?? 0;
        updateProgress.value = "下载更新…";
      } else if (event.event === "Progress") {
        downloaded += event.data.chunkLength;
        if (total > 0) updateProgress.value = `下载更新 ${Math.min(100, Math.floor(downloaded / total * 100))}%`;
      } else {
        updateProgress.value = "安装更新…";
      }
    });
    await invoke("restart_after_update");
  } catch {
    showToast("应用内更新失败，请从发布页下载安装包。", 6000);
  } finally {
    updateProgress.value = null;
  }
}

async function checkUpdate() {
  if (!isTauri()) return;
  try {
    const info = await invoke<UpdateInfo | null>("auth_update_available");
    if (!info) { update.value = null; return; }
    let dismissed = "";
    try {
      dismissed = localStorage.getItem(UPDATE_DISMISS_KEY) ?? "";
    } catch {
      // 读不到就当没关过
    }
    if (dismissed !== info.version) update.value = info;
  } catch {
    // 检查失败不打扰
  }
}

function dismissUpdate() {
  if (update.value) {
    try {
      localStorage.setItem(UPDATE_DISMISS_KEY, update.value.version);
    } catch {
      // 存不下就下次启动再提示一次
    }
  }
  update.value = null;
}

async function openUpdate() {
  const url = update.value?.url;
  if (!url) return;
  try {
    const { openUrl } = await import("@tauri-apps/plugin-opener");
    await openUrl(url);
  } catch {
    showToast(`打不开链接，请手动访问：${url}`, 6000);
  }
}

function acceptEula() {
  eulaAccepted.value = true;
  localStorage.setItem(eulaKey, "true");
  // 第一次用的人是在这一刻才第一次看到主界面的，开场动画该放给他看——
  // 否则"先只展示背景再落位"这段只有老用户（已经同意过的）才见得到。
  void nextTick(() => {
    if (shellEl.value) void playIntro(shellEl.value).finally(() => (introPending.value = false));
  });
}

function declineEula() {
  // 桌面端（Tauri webview）关掉这个窗口等于退出程序；浏览器里 close() 可能被拦，
  // 拦不掉也没关系——不同意就是不让往下走，界面本来就还停在须知页。
  window.close();
}
const builtinTemplateModules = import.meta.glob("../templates/*.json", { eager: true, import: "default" }) as Record<string, unknown>;

const status = ref("状态：未生成");
const form = reactive<GiveForm>(loadAutosave());
const preview = ref("");
const activeTab = ref(form.version === "bedrock" ? "基岩选项" : "文本");
const foodToolTab = ref("食物消耗");
const animationEnabled = ref(loadAnimation());

/**
 * 玻璃透明度（WWDC26 那根滑杆）。0 = 完全不透明，1 = 极清透。
 *
 * 这个值不只是"好不好看"，也是**可读性开关**：玻璃背后是动态内容，背后正好
 * 飘过一块亮色时，清透的那一端字是真的会看不清。所以它要能被用户自己调，
 * 而不是我们替所有人定死一个值。
 */
const glassClarity = ref(getClarity());
watch(glassClarity, (v) => setClarity(v));
const dirty = ref(false);
const toastText = ref("");
const modal = reactive({ open: false, title: "", message: "", error: false });
const fileInput = ref<HTMLInputElement | null>(null);
/**
 * 内置模板 + 万灯集收藏，现在合到一个弹窗里（原来是个下拉框）。
 *
 * 换成弹窗是因为要装的东西变多了：内置那几份 + 从万灯集收藏来的任意多份，
 * 而且收藏项还要能取消收藏、能看是谁做的。一个 `<select>` 塞不下这些。
 */
const templateModalOpen = ref(false);

/**
 * 模板库里"我收藏的"那一栏。
 *
 * 每次打开弹窗都重新拉：收藏是在万灯集那个弹窗里改的，缓存住的话用户收藏完
 * 回到模板库会看不到刚收的那份，只能重启软件。数据量是"一个人收藏几份"，
 * 重拉的成本可以忽略。
 */
interface FavoriteWork {
  id: string;
  title: string;
  icon: string | null;
  authorName: string;
}
const favoriteTemplates = ref<FavoriteWork[]>([]);
const favoritesLoading = ref(false);

async function loadFavoriteTemplates() {
  if (!isTauri()) return;
  favoritesLoading.value = true;
  try {
    favoriteTemplates.value = await invoke<FavoriteWork[]>("plaza_list", {
      query: "kind=manual&favorites=true",
    });
  } catch {
    // 没登录 / 连不上服务器都会走到这儿。收藏栏空着就是了，内置模板照常能用——
    // 手动模式本来就该在完全离线的情况下可用。
    favoriteTemplates.value = [];
  } finally {
    favoritesLoading.value = false;
  }
}

watch(templateModalOpen, (open) => {
  if (open) void loadFavoriteTemplates();
});

/** 从模板库里直接载入一份收藏的万灯集模板。 */
async function useFavoriteTemplate(id: string, title: string) {
  try {
    const d = await invoke<{ payload: string }>("plaza_get", { id });
    void invoke("plaza_download", { id }).catch(() => {});
    useManualTemplate(d.payload, title);
    templateModalOpen.value = false;
  } catch (err) {
    showMessage("载入失败", err instanceof Error ? err.message : String(err), true);
  }
}
const itemPickerOpen = ref(false);
const pickBtnEl = ref<HTMLButtonElement | null>(null);
const templateBtnEl = ref<HTMLButtonElement | null>(null);
const { onEnter: onTplEnter, onLeave: onTplLeave } = useMorphPopup({
  getOrigin: () => templateBtnEl.value,
  getAnimate: () => animationEnabled.value,
});
/** 手动填表 / AI 自然语言 / 数据包 / 万灯集 / 管理页，共用顶部的版本选择。 */
type Mode = "manual" | "ai" | "datapack" | "plaza" | "admin";
const mode = ref<Mode>("manual");

/**
 * 万灯集刚打开时该看手动模板还是 AI 模板：跟着"进万灯集之前最后待的是哪个
 * 内容模式"走，纯图方便——页面里随时能用它自己的切换器换到另一侧。
 */
const lastContentMode = ref<"manual" | "ai">("manual");
watch(mode, (m) => {
  if (m === "manual" || m === "ai") lastContentMode.value = m;
});

/**
 * 管理页的入口只在**当前会话已经解锁过管理权限**时出现。
 *
 * 注意这不是安全边界，只是"要不要画这个 tab"——真正的拦截在服务端，每个
 * admin_* 命令都会独立再验一次会话上的标记，没解锁一律 404。
 */
const showAdminTab = computed(() => auth.value.adminVerified);

/**
 * 切模式。未登录点「AI 模式」时**不切过去**——停在手动模式，直接把登录框弹出来。
 *
 * 为什么不是像以前那样"先切进 AI 面板、再在面板里显示一块登录提示"：那样用户
 * 已经离开了手动模式，界面整个换了一套，却什么都干不了；而且切过去的那一下会
 * 放点灯动画，等于为一个进不去的地方演了一遍开场。现在动画只在真正能用的时候放。
 *
 * 登录成功后由 onAuthed 补上这次切换，那时 AiPanel 的 active 从 false 变 true，
 * 点灯动画照常触发——用户看到的顺序是「登录 → 灯亮 → 进 AI」，比反过来顺。
 */
function selectMode(next: Mode, event?: Event) {
  if (next === "ai" && authGated.value) {
    pendingAiSwitch.value = true;
    openAuth("login", event);
    // 顺手再确认一次门禁开关：如果是"启动那一刻连不上服务器"导致的误判，
    // 这一次刷新就能纠正过来，用户不用重启软件。
    void recheckAuth().then(() => {
      if (!authGated.value && pendingAiSwitch.value) {
        pendingAiSwitch.value = false;
        authModalOpen.value = false;
        mode.value = "ai";
      }
    });
    return;
  }
  mode.value = next;
}

/**
 * 用户没登录就把弹窗关掉了，那次"我要进 AI 模式"的意图就此作废。
 * 不清掉的话它会一直挂着，等到很久以后用户从账号区点登录时突然跳进 AI 模式——
 * 那是他这次完全没要求过的事。
 */
watch(authModalOpen, (open) => {
  if (!open) pendingAiSwitch.value = false;
});

/** 登录/注册成功。只有"被 AI 门禁拦下来"那条路径才顺势切进 AI 模式。 */
async function onAuthed() {
  // 【必须同步取】AuthModal 的顺序是 emit("authed") → open = false，而下面要
  // await。等 await 回来时，上面那个"关窗就清空 pendingAiSwitch"的 watch 早就
  // 跑过了，读到的一定是 false，模式切换永远不会发生。
  const wanted = pendingAiSwitch.value;
  pendingAiSwitch.value = false;
  await refreshAuth();
  if (wanted && !authGated.value) mode.value = "ai";
}
const generateButtonText = ref("生成指令");
const copyButtonText = ref("复制指令");
const rowFlash = reactive<Record<string, boolean>>({});
let toastTimer: number | undefined;

const enchantText = ref("耐久");
const enchantLevel = ref(1);
const selectedEnchantRow = ref(-1);
const attrText = ref("攻击伤害");
const attrAmount = ref(1);
const attrSlot = ref("任意");
const attrOperation = ref("加算");
const attrId = ref("");
const selectedAttrRow = ref(-1);
const blockSearch = ref("");
const blockText = ref("石头");
const blockType = ref("可放置");
const selectedBlockRow = ref(-1);
const toolBlock = ref("石头");
const toolRuleSpeed = ref(1);
const toolCorrect = ref("默认");
const selectedToolRow = ref(-1);

const visibleTabs = computed(() => {
  if (form.version === "bedrock") return ["方块", "基岩选项"];
  if (isJava121LegacyFamily(form.version)) return ["文本", "附魔", "属性", "方块", "基础", "食物工具"];
  return ["文本", "附魔", "属性", "方块", "基础", "死亡效果", "食物工具"];
});

/**
 * 物品/方块下拉用的目录要跟着版本走：基岩版是另一套 ID 体系，条目也不完全重合
 * （基岩独有 62 个物品 / 157 个方块，Java 独有的那些在基岩里根本不存在）。
 * 选基岩版时就该只看得到基岩真实有的东西，否则用户能选到一个基岩里没有的物品，
 * 生成出来的指令进游戏直接报错。
 *
 * 注意"食物工具"页的 toolBlock 不走这里——tool 组件是 Java 1.20.5+ 独有的，
 * 基岩版的 give 根本不输出它（见 buildBedrock），那边继续用 Java 方块表是对的。
 */
const itemCatalog = computed(() => getItemCatalog(form.version));
const enchantCatalog = computed(() => getEnchantmentCatalog(form.version));
const attributeCatalog = computed(() => getAttributeCatalog(form.version));
const blockCatalog = computed(() => getBlockCatalog(form.version));
const filteredBlocks = computed(() =>
  blockCatalog.value.filter((row) => matches(row, blockSearch.value)),
);
/**
 * 动画总开关挂到 <html> 上，不挂在 .app-shell 上。
 *
 * 原因见 style.css 里 .no-motion 那段：弹窗/下拉/toast 都 Teleport 到 body，
 * 挂在 shell 上的话它们全在选择器覆盖范围之外，关了动画照动。
 */
watch(
  animationEnabled,
  (on) => document.documentElement.classList.toggle("no-motion", !on),
  { immediate: true },
);

const shellClass = computed(() => ({ "app-shell": true }));
const shellEl = ref<HTMLElement | null>(null);

/**
 * 开场动画还没开始，界面要藏着。
 *
 * 【必须在模板里就是 opacity:0，不能等 playIntro 去设】playIntro 跑在挂载之后，
 * 那时第一帧已经画出去了——用户会先看到一整块完整的界面，然后它消失、再淡入。
 * 实测过这个 bug：外层玻璃的不透明度是 1.00 → 0.49 → 1.00，正好反了。
 *
 * 关了界面动画时初值就是 false，界面直接显示，不经过任何隐藏状态。
 */
const introPending = ref(
  animationEnabled.value &&
    !(typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches),
);
const legacyJava = computed(() => isJava121LegacyFamily(form.version));
const supportsTooltipDisplay = computed(() =>
  !isJava121LegacyFamily(form.version) &&
  !isJava1205Family(form.version) &&
  !isJava1212Family(form.version)
);
const supportsGlider = computed(() => getModernProfile(form.version).supportsGlider);
const supportsDeathProtection = computed(() => getModernProfile(form.version).supportsDeathProtection);
const versionOptions = computed(() => pairOptions(VERSIONS, "value"));
const slotOptions = computed(() => pairOptions(SLOTS));
const operationOptions = computed(() => pairOptions(OPERATIONS));
const limitTypeOptions = computed(() => pairOptions(LIMIT_TYPES));
const rarityOptions = computed(() => pairOptions(RARITIES));
const itemLockOptions = computed(() => pairOptions(ITEM_LOCK_MODES));
const correctForDropsOptions = computed(() => pairOptions(CORRECT_FOR_DROPS));
const glintOptions = computed(() => textOptions(["默认", "开启", "关闭"]));
const yesNoDefaultOptions = computed(() => textOptions(["默认", "是", "否"]));
const builtinTemplates = computed(() =>
  Object.entries(builtinTemplateModules).map(([path, data]) => {
    const fallback = path.split(/[\\/]/).pop()?.replace(/\.json$/i, "") || "未命名模板";
    const normalized = normalizeForm(data);
    return {
      label: normalized.templateName || fallback,
      value: fallback,
      data: normalized,
    };
  }),
);
const targetCatalog = [
  ["@s", "@s", "自己 self"],
  ["@p", "@p", "最近玩家 nearest player"],
  ["@a", "@a", "全部玩家 all players"],
  ["@r", "@r", "随机玩家 random player"],
  ["@e", "@e", "全部实体 all entities"],
] as const;

watch(
  form,
  () => {
    dirty.value = true;
    refreshPreviewIfGenerated();
  },
  { deep: true },
);

watch(animationEnabled, (value) => {
  localStorage.setItem(animationKey, JSON.stringify(value));
  showToast(value ? "界面动画已开启" : "界面动画已关闭");
});

watch(
  () => form.version,
  () => {
    pruneUnsupportedOptionsForVersion();
    if (!visibleTabs.value.includes(activeTab.value)) {
      activeTab.value = form.version === "bedrock" ? "基岩选项" : "文本";
    }
    if (!["食物消耗", "食用效果", "工具规则"].includes(foodToolTab.value)) {
      foodToolTab.value = "食物消耗";
    }
    status.value = form.version === "bedrock" ? "状态：基岩版模式" : `状态：${pairText(VERSIONS, form.version)} 模式`;
    const itemWarning = unsupportedItemMessage(form.version, form.item);
    if (itemWarning) showToast(itemWarning);
    refreshPreviewIfGenerated();
  },
);

const autosaveTimer = window.setInterval(() => {
  if (!dirty.value) return;
  localStorage.setItem(autosaveKey, serializeForm(form));
  dirty.value = false;
  status.value = "状态：已自动保存";
}, 1000);

// ---------------- 撤销 / 重做 / 重置 ----------------

/**
 * 表单的历史栈。
 *
 * 做法是**整份快照**（`JSON.stringify(form)`），不是命令模式的增量 diff。
 * 理由：这个表单有七个页签、几十个字段、四张可增删的行表（附魔/属性/方块/
 * 工具规则），而每一处修改的入口分散在十几个地方（下拉、输入框、行表的
 * 增删改、载入模板、切版本时的自动裁剪…）。要做增量就得在每一个入口都
 * 记一笔，漏一个就会出现"撤销之后状态串了"——那种 bug 极难复现也极难查。
 * 整份快照的代价只是几 KB 字符串，换来的是"不可能漏记"。
 *
 * 快照在**防抖之后**才入栈：连续敲字是一次编辑意图，不该变成二十步撤销。
 */
const HISTORY_LIMIT = 60;
const history: string[] = [JSON.stringify(form)];
/** 当前停在历史里的第几步。撤销/重做移动它，新编辑会砍掉它后面的分支。 */
const historyIndex = ref(0);
/**
 * 正在由撤销/重做本身改写表单。
 *
 * 没有这个标志的话，撤销触发的那次表单变化会被下面的 watch 当成"用户又改了
 * 一次"再压一条历史进去，于是撤销一步、历史长一条，永远退不回去。
 */
let restoring = false;
let historyTimer: number | undefined;

const canUndo = computed(() => historyIndex.value > 0);
const canRedo = computed(() => historyIndex.value < history.length - 1);

function pushHistory() {
  const snapshot = JSON.stringify(form);
  if (snapshot === history[historyIndex.value]) return; // 没真的变，不记
  // 从中间撤销之后又做了新修改：后面那段分支作废，这是撤销栈的标准语义。
  history.splice(historyIndex.value + 1);
  history.push(snapshot);
  if (history.length > HISTORY_LIMIT) history.shift();
  historyIndex.value = history.length - 1;
}

watch(
  form,
  () => {
    if (restoring) return;
    window.clearTimeout(historyTimer);
    // 400ms：比一次连续输入的间隔长，比"改完一处停下来想想"短。
    historyTimer = window.setTimeout(pushHistory, 400);
  },
  { deep: true },
);

function restoreSnapshot(snapshot: string) {
  restoring = true;
  // 直接 Object.assign 而不是走 applyFormData：快照就是这个表单自己刚才的
  // 样子，不需要再 normalize 一遍（normalize 会补默认值，而"用户手动清空了
  // 某一项"和"这一项没填"在快照里是要区分的）。
  Object.assign(form, JSON.parse(snapshot));
  refreshPreviewIfGenerated();
  // 等这一轮响应式更新跑完再放开标志，否则 deep watch 还是会看到这次变化。
  void nextTick(() => {
    restoring = false;
  });
}

function undo() {
  window.clearTimeout(historyTimer);
  // 【先补一条】用户可能改完还没到 400ms 就按了 Ctrl+Z。不补的话那次修改
  // 从没进过历史，撤销会跳过它直接退到更早的状态，感觉像"撤销撤多了"。
  pushHistory();
  if (!canUndo.value) {
    showToast("没有可以撤销的了");
    return;
  }
  historyIndex.value -= 1;
  restoreSnapshot(history[historyIndex.value]);
  status.value = "状态：已撤销";
}

function redo() {
  if (!canRedo.value) {
    showToast("没有可以重做的了");
    return;
  }
  historyIndex.value += 1;
  restoreSnapshot(history[historyIndex.value]);
  status.value = "状态：已重做";
}

/** 清空所有输入，回到打开软件时的空白表单。会进历史，所以能撤销回来。 */
function resetForm() {
  if (!confirm("清空所有输入，回到空白表单？\n（可以用撤销退回来）")) return;
  window.clearTimeout(historyTimer);
  pushHistory();
  Object.assign(form, createDefaultForm());
  preview.value = "";
  status.value = "状态：已重置";
  pushHistory();
  showToast("已重置");
}

/**
 * Ctrl+Z / Ctrl+Y（以及 Ctrl+Shift+Z）。
 *
 * 在输入框里打字时**不接管**：那时候浏览器自己的文本撤销才是用户想要的，
 * 抢过来会让人没法撤销刚打错的那几个字。
 */
function onHistoryKey(e: KeyboardEvent) {
  if (!e.ctrlKey && !e.metaKey) return;
  const el = e.target as HTMLElement | null;
  const tag = el?.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || el?.isContentEditable) return;
  if (mode.value !== "manual") return;

  const key = e.key.toLowerCase();
  if (key === "z" && !e.shiftKey) {
    e.preventDefault();
    undo();
  } else if (key === "y" || (key === "z" && e.shiftKey)) {
    e.preventDefault();
    redo();
  }
}
window.addEventListener("keydown", onHistoryKey);

onBeforeUnmount(() => {
  window.clearInterval(autosaveTimer);
  window.clearTimeout(historyTimer);
  window.removeEventListener("keydown", onHistoryKey);
});

onMounted(() => {
  // 须知内容如果短到不用滚动就能看完（小字号/大窗口），不该因为用户压根没机会
  // 触发 scroll 事件就一直卡在"未同意"按钮不能点，挂载后主动检查一次。
  void nextTick(checkEulaScrolled);
  // 登录态在这一层拉，不放 AiPanel 里：门禁判断发生在这儿的模式切换按钮上，
  // 拉取要早于用户可能点到「AI 模式」的那一刻。
  void recheckAuth();
  void checkUpdate();
  void refreshOperations();
  refreshTimer = window.setInterval(() => {
    void checkUpdate();
    void refreshOperations();
  }, 120_000);
  // 液态玻璃：按选择器认领所有浮层，后来 v-if 挂上来的弹窗也会自动接管。
  // 不支持 SVG 滤镜的引擎（macOS 的 WKWebView）里它直接空转，交给 CSS 降级。
  // 灯的图片路径是 Vite 打过哈希的，CSS 写不出来，运行时注入给 .shell-frost 用。
  document.documentElement.style.setProperty("--bg-lantern", `url(${lanternUrl})`);
  uninstallGlass = installLiquidGlass();
  // F11 全屏。挂在 capture 阶段，光标在输入框/富文本里也能按（见 logic/fullscreen.ts）。
  uninstallFullscreen = installFullscreen();
  // 开场：先只有背景，界面再一块块落位。节奏和"为什么用 WAAPI"见 logic/intro.ts。
  // 须知门禁还没过的时候不放——那时 shell 根本没挂载，等用户点完同意再说。
  void nextTick(() => {
    if (shellEl.value) void playIntro(shellEl.value).finally(() => (introPending.value = false));
  });
});

let uninstallGlass: (() => void) | undefined;
let uninstallFullscreen: (() => void) | undefined;
onBeforeUnmount(() => {
  window.clearInterval(refreshTimer);
  uninstallGlass?.();
  uninstallFullscreen?.();
});

function loadAutosave(): GiveForm {
  const saved = localStorage.getItem(autosaveKey);
  if (!saved) return createDefaultForm();
  try {
    const form = parseStoredForm(JSON.parse(saved));
    status.value = "状态：已恢复上次内容";
    return form;
  } catch {
    return createDefaultForm();
  }
}

function loadAnimation(): boolean {
  const saved = localStorage.getItem(animationKey);
  return saved === null ? true : saved === "true";
}

function selectItem(name: string) {
  form.item = name;
  pulseRow("item");
}

function addEnchant() {
  const row: EnchantRow = { id: enchantText.value, level: enchantLevel.value };
  form.enchantments.push(row);
  selectedEnchantRow.value = form.enchantments.length - 1;
  pulseRow(`enchant-${selectedEnchantRow.value}`);
}

function addAttribute() {
  const row: AttributeRow = {
    type: attrText.value,
    amount: attrAmount.value,
    slot: attrSlot.value,
    operation: attrOperation.value,
    id: attrId.value || String(Date.now() + form.attributes.length),
  };
  form.attributes.push(row);
  selectedAttrRow.value = form.attributes.length - 1;
  pulseRow(`attr-${selectedAttrRow.value}`);
}

function addBlock() {
  const row: BlockLimitRow = { block: blockText.value, type: blockType.value };
  form.blockLimits.push(row);
  selectedBlockRow.value = form.blockLimits.length - 1;
  pulseRow(`block-${selectedBlockRow.value}`);
}

function addToolRule() {
  const row: ToolRuleRow = {
    blocks: [mapCatalog(blockCatalog.value, toolBlock.value)],
    speed: fmtNumber(toolRuleSpeed.value),
    correct_for_drops: toolCorrect.value,
  };
  form.toolRules.push(row);
  selectedToolRow.value = form.toolRules.length - 1;
  pulseRow(`tool-${selectedToolRow.value}`);
}

function removeSelected<T>(rows: T[], selected: { value: number }) {
  if (selected.value < 0) return;
  rows.splice(selected.value, 1);
  selected.value = Math.min(selected.value, rows.length - 1);
}

function removeEnchant() {
  removeSelected(form.enchantments, selectedEnchantRow);
}

function removeAttribute() {
  removeSelected(form.attributes, selectedAttrRow);
}

function removeBlock() {
  removeSelected(form.blockLimits, selectedBlockRow);
}

function removeToolRule() {
  removeSelected(form.toolRules, selectedToolRow);
}

function generate() {
  try {
    const command = buildGiveCommand(form);
    preview.value = command;
    status.value = `状态：已生成，长度 ${command.length}`;
    pulseButton(generateButtonText, "已生成", "生成指令");
    pulseRow("preview");
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    status.value = `错误：${message}`;
    showMessage("生成失败", message, true);
  }
}

function refreshPreviewIfGenerated() {
  if (!preview.value.trim()) return;
  try {
    preview.value = buildGiveCommand(form);
  } catch {
    // Keep the last valid generated command while the user is editing an incomplete form.
  }
}

function pruneUnsupportedOptionsForVersion() {
  if (isJava121LegacyFamily(form.version)) {
    form.glider = false;
    form.deathProtection = false;
    form.deathEffects = [];
    form.hiddenComponents = "";
    form.consumeSound = "";
    form.consumeParticles = "默认";
    if (activeTab.value === "死亡效果") activeTab.value = "基础";
  } else if (isJava1205Family(form.version)) {
    form.glider = false;
    form.deathProtection = false;
    form.deathEffects = [];
    form.hiddenComponents = "";
    form.consumableEnabled = false;
    form.consumeSound = "";
    form.consumeParticles = "默认";
    form.consumeEffects = [];
    form.attributes = [];
    if (activeTab.value === "死亡效果") activeTab.value = "基础";
  } else if (isJava1212Family(form.version)) {
    form.hiddenComponents = "";
  }
}

function applyFormData(value: unknown) {
  Object.assign(form, parseStoredForm(value));
  pruneUnsupportedOptionsForVersion();
  refreshPreviewIfGenerated();
}

async function copy() {
  try {
    await navigator.clipboard.writeText(preview.value);
    pulseButton(copyButtonText, "已复制", "复制指令");
    pulseRow("preview");
    showToast("已复制");
  } catch {
    showToast("复制失败，请手动复制");
  }
}

async function saveTemplate() {
  const payload = serializeForm(form, 2);
  const filename = `${(form.templateName.trim() || "未命名模板").replace(/[\\/:*?"<>|]/g, "_")}.json`;

  if (isTauri()) {
    try {
      const path = await save({
        defaultPath: filename,
        filters: [{ name: "JSON 模板", extensions: ["json"] }],
      });
      if (!path) return;
      await writeTextFile(path, payload);
      showToast(`模板已保存到 ${path}`, 4000);
    } catch (error) {
      showMessage("保存失败", error instanceof Error ? error.message : String(error), true);
    }
    return;
  }

  const blob = new Blob([payload], { type: "application/json;charset=utf-8" });
  const link = document.createElement("a");
  link.href = URL.createObjectURL(blob);
  link.download = filename;
  link.click();
  URL.revokeObjectURL(link.href);
  showToast("模板已保存到浏览器默认下载目录");
}

function loadTemplate() {
  fileInput.value?.click();
}

async function handleTemplateFile(event: Event) {
  const input = event.target as HTMLInputElement;
  const file = input.files?.[0];
  input.value = "";
  if (!file) return;

  try {
    const text = await file.text();
    applyFormData(JSON.parse(text));
    status.value = "状态：模板已读取";
    showToast("模板已读取");
  } catch (error) {
    showMessage("读取失败", error instanceof Error ? error.message : String(error), true);
  }
}

function applyBuiltinTemplate(value: string) {
  if (!value) return;
  const template = builtinTemplates.value.find((item) => item.value === value);
  if (!template) return;
  applyFormData(template.data);
  status.value = `状态：已载入内置模板 ${template.label}`;
  showToast("内置模板已载入");
  templateModalOpen.value = false;
}

/**
 * 万灯集里"用这个"点下来之后。
 *
 * 手动模板的 payload 是一份表单 JSON。**必须走 normalizeForm**（applyFormData
 * 内部做的事）而不是直接塞进 form：那份 JSON 来自别的用户、可能是别的版本
 * 的软件存的，字段缺失或多余都可能。
 */
function useManualTemplate(payload: string, title: string) {
  try {
    applyFormData(JSON.parse(payload));
    status.value = `状态：已载入万灯集模板 ${title}`;
    showToast(`已载入「${title}」`);
  } catch (err) {
    // 版本太新不是"内容坏了"，是该升级软件了——两种情况给两句不同的话。
    const message =
      err instanceof NewerTemplateError
        ? err.message
        : `内容不是有效的表单数据：${err instanceof Error ? err.message : String(err)}`;
    showMessage("这份模板载入失败", message, true);
  }
}

/** AiPanel 里 userText/usePrompt 的类型都靠 defineExpose 推出来，模板 ref
 *  拿到的就是这个形状——不用另外手写一份接口来描述"暴露了什么"。 */
const aiPanelRef = ref<InstanceType<typeof AiPanel> | null>(null);

/** 万灯集"手动模板"那一侧点了"用这个"：载入表单，顺手切回手动模式看效果。 */
function useManualFromPlaza(payload: string, title: string) {
  useManualTemplate(payload, title);
  mode.value = "manual";
}

/** 万灯集"AI 模板"那一侧点了"用这个"：塞进 AI 输入框，切回 AI 模式。 */
function useAiFromPlaza(payload: string, title: string) {
  aiPanelRef.value?.usePrompt(payload, title);
  mode.value = "ai";
}

function showMessage(title: string, message: string, error = false) {
  if (error) reportError("message", `${title}：${message}`);
  modal.title = title;
  modal.message = message;
  modal.error = error;
  modal.open = true;
}

function showToast(message: string, duration = 1800) {
  // 失败类提示也算一次错误记录（大部分操作失败都是走 toast 告诉用户的）
  if (/失败|出错|错误|无法/.test(message)) reportError("toast", message);
  toastText.value = message;
  if (toastTimer !== undefined) window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => {
    toastText.value = "";
    toastTimer = undefined;
  }, duration);
}

function pulseButton(target: { value: string }, text: string, original: string) {
  target.value = text;
  window.setTimeout(() => {
    target.value = original;
  }, 700);
}

function pulseRow(key: string) {
  rowFlash[key] = false;
  window.requestAnimationFrame(() => {
    rowFlash[key] = true;
    window.setTimeout(() => {
      rowFlash[key] = false;
    }, 580);
  });
}

function displayBlocks(value: string[] | string): string {
  return Array.isArray(value) ? value.join(",") : value;
}

function pairOptions(rows: readonly (readonly [string, string, ...unknown[]])[], mode: "label" | "value" = "label"): SelectOption[] {
  return rows.map((row) => ({
    label: String(row[0]),
    value: mode === "value" ? String(row[1]) : String(row[0]),
    description: typeof row[2] === "string" ? row[2] : undefined,
  }));
}

function textOptions(items: string[]): SelectOption[] {
  return items.map((item) => ({ label: item, value: item }));
}
</script>

<template>
  <!-- 按钮用的折射滤镜。
       面板/弹窗**不在这里**——它们的折射由 logic/glass.ts 在运行时按元素实际
       尺寸生成（边缘位移图，中间不扭、只有边缘一圈弯折，见那个文件的头注释）。
       按钮留在这套 feTurbulence 里是权衡的结果：位移图必须逐元素按尺寸生成，
       而按钮又多又小，给每个按钮挂一个 ResizeObserver 加一份 4KB 的滤镜串
       不划算；而按钮那么小，边缘折射和噪声折射肉眼也分不出来。 -->
  <svg width="0" height="0" style="position: absolute" aria-hidden="true">
    <defs>
      <filter id="lensBtnNormal" x="-40%" y="-40%" width="180%" height="180%">
        <feTurbulence type="fractalNoise" baseFrequency="0.02 0.03" numOctaves="2" seed="3" result="noise" />
        <feGaussianBlur in="noise" stdDeviation="5" result="soft" />
        <feDisplacementMap in="SourceGraphic" in2="soft" scale="14" xChannelSelector="R" yChannelSelector="G" />
      </filter>
      <filter id="lensBtnPressed" x="-50%" y="-50%" width="200%" height="200%">
        <feTurbulence type="fractalNoise" baseFrequency="0.017 0.026" numOctaves="2" seed="27" result="noise" />
        <feGaussianBlur in="noise" stdDeviation="4" result="soft" />
        <feDisplacementMap in="SourceGraphic" in2="soft" scale="34" xChannelSelector="R" yChannelSelector="G" />
      </filter>
    </defs>
  </svg>

  <!--
    背景层。三件东西叠在一起，从下到上：
      1. body 那片三段蓝色渐变（在 style.css 里）
      2. 一圈以灯为中心的青色光晕，越靠中心越亮
      3. 灵魂灯笼本体

    【光晕是静止的，不做呼吸动画】两个原因：一是 backdrop-filter 的结果依赖
    背后的合成内容，背景只要一动，上面所有玻璃每帧都要重算，整个界面会掉到
    个位数帧率（这一课已经付过学费了）；二是 apple-design 那份材质指南里明确
    提到要避开"全视口缓慢循环的背景动效"，那正是最容易引发不适的一类。

    aria-hidden：纯装饰，读屏软件不该念它。
  -->
  <div class="app-bg" aria-hidden="true">
    <div class="app-bg-glow"></div>
    <img :src="lanternUrl" class="app-bg-lantern" alt="" draggable="false" />
  </div>

  <div v-if="!eulaAccepted" class="eula-gate">
    <div class="eula-box">
      <h2>使用须知与隐私说明</h2>
      <div ref="eulaTextEl" class="eula-text" @scroll="checkEulaScrolled">
        <p class="eula-lead">
          本软件分为<strong>手动模式</strong>和 <strong>AI 模式</strong>两部分。
          手动模式完全在你的电脑本地运行，<strong>不联网、不收集任何信息</strong>；
          只有当你主动使用 AI 模式时，才需要注册账号并联网。下面第三、四节专门讲这件事，请重点看。
        </p>

        <h3>一、软件授权（开源）</h3>
        <p>
          本客户端是<strong>自由软件</strong>，版权归 ReQiao 所有，按
          <strong>GNU Affero 通用公共许可证第 3 版或更高版本（AGPL-3.0-or-later）</strong>授权。
          在遵守该许可证的前提下，你可以自由地运行、研究、修改和再分发本软件，
          <strong>包括查看和使用它的源代码</strong>——不需要另外取得开发者许可。
        </p>
        <p>
          许可证要求你在再分发（含分发修改版）时保留版权声明、并以同一许可证授权衍生作品。
          完整条款以随程序分发的 LICENSE 文件为准，源代码在
          <span class="eula-mono">github.com/ReQiao/soul-lantern</span>。
        </p>
        <p>
          <strong>AI 模式连接的服务端不属于本软件</strong>：它是开发者自行运营的独立作品，
          不随本客户端分发，也不以 AGPL 授权。本协议第三节起讲的都是使用那个服务的条款。
        </p>

        <h3>二、使用服务时的禁止行为</h3>
        <p>
          本节约束的是<strong>你对开发者所运营服务的使用</strong>，不是对软件本身的限制——
          软件本身的权利以第一节的 AGPL 授权为准。使用 AI 模式时你不得：
        </p>
        <ul>
          <li>
            以脚本、自动化程序或其他非正常手段批量注册账号、批量索取短信验证码、
            绕过计费或干扰服务器正常运行；
          </li>
          <li>使用他人的手机号注册，或将账号出借、出租、转售给他人；</li>
          <li>移除、隐藏或篡改本软件内的版权声明与许可证文件（这同时也是 AGPL 本身的要求）。</li>
        </ul>
        <p>
          <strong>关于灵魂币与激活码</strong>：它们购买的是<strong>AI 服务的调用额度</strong>
          （用于支付上游大模型的真实调用成本），<strong>不是软件许可</strong>。
          本客户端按 AGPL 免费授权，不出售也无法出售；不购买任何额度，手动模式依然完整可用。
        </p>

        <h3>三、账号与手机号（个人信息处理告知）</h3>
        <p>
          <strong>只有使用 AI 模式才需要注册账号。</strong>注册时我们会收集你的
          <strong>用户名、密码和手机号码</strong>，用途仅限于以下三项，不作他用：
        </p>
        <ul>
          <li><strong>手机号</strong>——通过短信验证码完成注册验证、找回密码，以及在账号异常时作为唯一的身份凭据；</li>
          <li><strong>用户名与密码</strong>——用于登录。密码以加盐哈希形式存储，开发者无法查看你的原始密码；</li>
          <li><strong>灵魂币余额与消费记录</strong>——用于计费，也让你换电脑、重装系统之后余额还在。</li>
        </ul>
        <p>
          <strong>关于短信</strong>：验证码短信经由阿里云发出，短信开头方括号里显示的是
          <strong>短信服务商的签名，不是"灵魂灯笼"</strong>。这不是诈骗短信，请以你在本软件内主动点击"获取验证码"
          为准；你没有操作过却收到验证码时，请不要提供给任何人。
        </p>
        <p>
          <strong>存储与共享</strong>：上述信息存储在开发者自行租用的服务器上，
          <strong>不会出售、不会共享给任何第三方</strong>，也不用于广告或用户画像。
          手机号仅在向短信服务商发送验证码时传递给该服务商，用完即止。
        </p>
        <p>
          <strong>你的权利</strong>：你可以随时查询、更正你的账号信息，或要求注销账号并删除全部相关数据。
          注销后余额与消费记录一并清除且不可恢复。目前的办理渠道是本项目的
          GitHub Issues（<span class="eula-mono">github.com/ReQiao/soul-lantern</span>）。
        </p>
        <p>
          <strong>未成年人</strong>：如果你未满 14 周岁，请在监护人陪同下阅读本协议，
          并在取得监护人同意后再注册使用 AI 模式。
        </p>

        <h3>四、AI 生成、灵魂币与计费</h3>
        <p>
          AI 模式会把你输入的<strong>需求描述</strong>发送到开发者的服务器，再由服务器转发给第三方大模型服务商处理。
          请不要在描述里填写真实姓名、住址、账号密码等与生成指令无关的个人信息。
        </p>
        <p>
          AI 生成按<strong>真实调用量</strong>折算扣除灵魂币，不是固定单价。
          灵魂币可通过注册赠送、反馈奖励、贡献者计划或爱发电购买获得。
          购买价格以结账页为准，付款后可使用爱发电订单号兑换对应套餐的灵魂币。
        </p>
        <p>
          测试期间可以选择<strong>「使用自己的 API key」</strong>：此时你的 key 加密保存在本机，
          需求描述由你的电脑直接发给你选择的模型服务商，<strong>key 不经过开发者的服务器</strong>；
          服务器只接收 AI 的输出用来生成指令。该功能正式版会关闭。
        </p>
        <p>
          AI 的输出可能出错。软件已经用确定性构建器兜住语法合法性，
          但<strong>不保证生成结果符合你的预期</strong>，请在使用前自行确认。
        </p>

        <h3>五、免责</h3>
        <p>
          本软件按"现状"提供，不对因使用本软件（含 AI 生成的指令、一键部署功能）
          导致的存档损坏、数据丢失或其他后果承担责任，<strong>请自行做好存档备份后再使用一键部署功能</strong>。
        </p>
        <p>
          服务器可能因维护、故障、欠费、第三方服务中断等原因暂时或永久不可用。
          开发者会尽力维持服务，但不对服务的持续可用性作出承诺。
        </p>

        <h3>六、违约与协议变更</h3>
        <p>
          违反上述条款的，开发者保留通过一切合法手段（包括但不限于中止账号、公开说明情况、提起诉讼）
          追究相应法律责任的权利。
        </p>
        <p>
          本协议如有实质性修改，软件会在下次启动时再次向你完整展示并请求同意，
          不会沿用你此前的同意。
        </p>
        <h3>七、贡献者计划（自愿，可随时更改）</h3>
        <p>
          你可以<strong>自愿</strong>选择把一些使用数据发给开发者，帮忙发现问题、改进 AI 生成，
          并获得一次性的灵魂币奖励。<strong>默认不加入</strong>，不加入不影响任何功能。
        </p>
        <ul>
          <li><strong>不贡献</strong>——不上报任何数据。</li>
          <li>
            <strong>贡献者</strong>（奖励 1000 灵魂币）——上报<strong>电脑架构信息</strong>
            （系统版本、CPU、内存、屏幕尺寸、软件版本）和<strong>出错时的操作记录</strong>
            （最近点了哪些按钮、错误信息）。<strong>不记录你在输入框里打的字</strong>，
            也不收集主机名、系统用户名、硬件序列号。
          </li>
          <li>
            <strong>高级贡献者</strong>（奖励 2000 灵魂币，含贡献者那一档）——在贡献者的基础上，
            再上报 <strong>AI 模式里你输入的提示词和 AI 的输出结果</strong>。
          </li>
        </ul>
        <p>
          数据只用于排查问题和改进本软件，存放在开发者的服务器上，<strong>不出售、不共享给第三方</strong>。
          你可以<strong>随时</strong>在「设置」里降级或退出，退出后不再上报；
          <strong>升级后 30 天内降级或退出，会收回那一档的奖励</strong>（余额不够的话扣到 0）。
          奖励每个账号每档只发一次。需要删除已上报的数据，请通过第三节的渠道联系。
        </p>
        <p>
          点击下方"我已阅读并同意"，即表示你已完整阅读、理解并同意接受本协议的全部条款，
          <strong>并同意开发者按第三节所述的目的和范围处理你的手机号等个人信息</strong>；
          如不同意，请勿使用本软件。
        </p>
      </div>
      <div class="eula-contributor">
        <span class="field-label">贡献者计划（第七节，可选）</span>
        <div class="eula-contributor-options">
          <label v-for="(name, lvl) in EULA_LEVEL_NAMES" :key="lvl" class="check-line">
            <input v-model="eulaContributor" type="radio" :value="lvl" @change="eulaConfirming = false" />
            {{ name }}<span v-if="lvl === 1" class="eula-reward">+1000</span><span v-if="lvl === 2" class="eula-reward">+2000</span>
          </label>
        </div>
        <p v-if="eulaConfirming" class="eula-contributor-confirm">
          你选择了<strong>{{ EULA_LEVEL_NAMES[eulaContributor] }}</strong>：将按第七节上报{{ eulaContributor === 2 ? "电脑架构信息、出错时的操作记录，以及 AI 提示词和输出" : "电脑架构信息和出错时的操作记录" }}。登录后生效，奖励发到账号上。确认的话再点一次「确认并同意」。
        </p>
      </div>
      <div class="eula-actions">
        <button type="button" @click="declineEula">不同意（退出）</button>
        <button type="button" class="primary-btn" :disabled="!eulaScrolledToEnd" @click="onEulaAgree">
          {{ !eulaScrolledToEnd ? "请先滑到底部" : eulaConfirming ? "确认并同意" : "我已阅读并同意" }}
        </button>
      </div>
    </div>
  </div>

  <main
    v-else
    ref="shellEl"
    :class="shellClass"
    :style="introPending ? { opacity: 0 } : undefined"
  >
    <!-- 预先模糊好的背景副本，就是这块面板的"毛玻璃"。
         用它而不是 backdrop-filter 的原因见 style.css 里 .shell-frost 的注释。 -->
    <div class="shell-frost" aria-hidden="true"></div>
    <section class="card top-card">
      <div class="brand-group">
        <div class="logo"></div>
        <h1>Give指令生成器</h1>
        <div class="mode-switch" role="tablist">
          <button
            type="button"
            role="tab"
            :aria-selected="mode === 'manual'"
            :class="{ active: mode === 'manual' }"
            @click="selectMode('manual')"
          >手动模式</button>
          <button
            type="button"
            role="tab"
            :aria-selected="mode === 'ai'"
            :class="{ active: mode === 'ai' }"
            @click="selectMode('ai', $event)"
          >AI 模式</button>
          <button
            type="button"
            role="tab"
            :aria-selected="mode === 'datapack'"
            :class="{ active: mode === 'datapack' }"
            @click="selectMode('datapack')"
          >数据包</button>
          <button
            type="button"
            role="tab"
            :aria-selected="mode === 'plaza'"
            :class="{ active: mode === 'plaza' }"
            @click="selectMode('plaza')"
          >万灯集</button>
          <!-- 只有解锁过管理权限的会话才看得到这个 tab。退出登录/重新登录之后
               它会自己消失，因为 adminVerified 是跟着服务端会话走的。 -->
          <button
            v-if="showAdminTab"
            type="button"
            role="tab"
            :aria-selected="mode === 'admin'"
            :class="{ active: mode === 'admin' }"
            @click="selectMode('admin')"
          >管理</button>
        </div>
        <button
          ref="settingsBtnEl"
          type="button"
          class="settings-btn"
          aria-label="设置"
          title="设置"
          @click="settingsOpen = true"
        >
          <!-- 只放图标：顶部这一栏在默认窗口宽度下本来就挤，文字按钮会把右边工具条挤成竖排 -->
          <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <circle cx="12" cy="12" r="3" />
            <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
          </svg>
        </button>
      </div>
      <!--
        两套顶部工具条一直同时挂载，用 grid 叠在同一格里（跟下面 split-layout/ai-card
        用的是同一招），只用 opacity+inert 切换可见/可交互——绝不能用 v-if/v-else。
        原因：manual 工具条按钮多，AI 工具条只有一个版本选择器，两者自然高度不同；
        如果互斥挂载，切换模式那一刻顶部栏高度会瞬间变化，这一行是 CSS Grid 的
        "auto" 行，一变高度就挤压/让出下面 1fr 内容行的空间，看起来像整页跳了一下——
        这个跳动只跟"顶部栏瞬间变了多高"有关，跟界面动画开关完全无关，所以之前
        单纯做过渡动画/钉 grid-row 都没能根治。两套工具条一直都在，取两者中较高的
        那个作为顶部栏的固定高度，模式切换时顶部栏高度压根不会变，也就没有可跳的了。
      -->
      <div class="top-form-stack">
        <div class="top-form ai-top-form" :class="{ 'stack-hidden': mode !== 'ai' }" :inert="mode !== 'ai'">
          <span class="field-label">版本<InfoTip text="AI 生成的指令会按这个版本的语法构建。" /></span>
          <CustomSelect v-model="form.version" :options="versionOptions" />
        </div>
        <!-- 判断写 `!== 'manual'` 而不是 `=== 'ai'`：加了管理页这个第三种模式
             之后，`=== 'ai'` 会让手动模式那一整条工具条（模板名、保存/读取、
             生成、复制）在管理页里继续露着。 -->
        <div class="top-form" :class="{ 'stack-hidden': mode !== 'manual' }" :inert="mode !== 'manual'">
          <span class="field-label">模板名<InfoTip text="保存模板时使用这个名称作为 JSON 文件名。" /></span>
          <input v-model="form.templateName" class="template-input" />
          <button ref="templateBtnEl" type="button" @click="templateModalOpen = true">模板库</button>
          <button type="button" @click="saveTemplate">保存模板</button>
          <button type="button" @click="loadTemplate">读取模板</button>
          <button type="button" :disabled="!canUndo" title="Ctrl+Z" @click="undo">撤销</button>
          <button type="button" :disabled="!canRedo" title="Ctrl+Y" @click="redo">重做</button>
          <button type="button" @click="resetForm">重置</button>
          <button type="button" @click="copy">{{ copyButtonText }}</button>
          <button class="primary-btn" type="button" @click="generate">{{ generateButtonText }}</button>
          <input ref="fileInput" accept="application/json,.json" hidden type="file" @change="handleTemplateFile" />
        </div>
      </div>
    </section>

    <!-- v-show，不是 v-if：同上面手动面板的道理，切走再切回不能丢用户已经打好的字/生成结果。
         :active 单独传 mode==='ai'，给 AiPanel 用来判断"这次是不是刚切进来"，
         好在每次切入时重放点灯特效——面板本身常驻挂载，不能再靠组件创建时机触发动画了。 -->
    <div v-if="operations?.announcement" class="operations-announcement" role="status">
      {{ operations.announcement }}
    </div>
    <AiPanel
      ref="aiPanelRef"
      v-show="mode === 'ai'"
      :operations="operations"
      :active="mode === 'ai'"
      :version="form.version"
      :animate="animationEnabled"
      @toast="showToast"
      @update:version="form.version = $event"
    />

    <!-- 万灯集。用 v-if 而不是 v-show：每次进来都要重新拉一遍列表（收藏/点赞/
         发布随时在变，缓存住只会让人对着旧数字逛），不像手动/AI 面板那样
         需要在切走的时候保住一份正在编辑的状态。
         manualPayload/aiPayload 两份都传：具体发布哪一份由页面里的 kind
         切换决定，这边不该替用户决定"发布的时候到底是哪一份"。 -->
    <PlazaPanel
      v-if="mode === 'plaza'"
      :manual-payload="serializeForm(form)"
      :ai-payload="aiPanelRef?.userText ?? ''"
      :default-kind="lastContentMode"
      @use-manual="useManualFromPlaza"
      @use-ai="useAiFromPlaza"
      @toast="showToast"
    />

    <!-- 数据包模式，现在是空壳，没有要保住的编辑状态，用 v-if。 -->
    <DatapackPanel v-if="mode === 'datapack'" />

    <!-- 管理页。用 v-if 而不是 v-show：它是极少数人极少数时候才进的地方，
         没必要为它常驻一份 DOM 和一堆 watch。 -->
    <AdminPanel v-if="mode === 'admin'" :active="mode === 'admin'" @toast="showToast" />

    <!--
      故意不用 <Transition> 包裹手动内容：实测证明哪怕只给 enter 定义 CSS、
      leave 完全不定义过渡属性，Vue 的 <Transition> 组件本身（不是 CSS）也会
      用两次 requestAnimationFrame 做双缓冲来切换 class，这个 JS 层面的开销
      在低性能设备 / CPU 降速下会被放大成好几帧的延迟，足以让"旧内容还在
      但已经切到别的模式"这个冲突画面重新出现（4x CPU 降速下实测复现）。
      v-show 不套 Transition 就是纯粹的同步 display 切换，没有这个开销，
      这是唯一在降速测试下验证过绝对不会闪的写法。
    -->
    <section v-show="mode === 'manual'" class="split-layout">
      <aside class="card side-panel">
        <div class="form-grid">
          <span class="field-label">版本<InfoTip text="选择 Java 组件语法或基岩版基础 give 语法。Java 功能更多，基岩版更偏基础参数。" /></span>
          <CustomSelect v-model="form.version" :options="versionOptions" />

          <span class="field-label">目标<InfoTip text="@a 是所有玩家，@p 是最近玩家，@s 是自己，@e 是全部实体。" /></span>
          <CatalogCombo v-model="form.target" :catalog="targetCatalog" placeholder="@a" />

          <span class="field-label">物品<InfoTip text="可以输入中文名、minecraft:ID 或不带 minecraft: 的 ID，按 Tab 可补全；也可以点「选择」从分类列表里挑。" /></span>
          <div class="item-field">
            <CatalogCombo v-model="form.item" :catalog="itemCatalog" placeholder="选择或输入物品" />
            <button ref="pickBtnEl" class="pick-btn" type="button" @click="itemPickerOpen = true">选择…</button>
          </div>

          <span class="field-label">数量<InfoTip text="生成物品数量。可以直接输入，也可以用右侧箭头微调。" /></span>
          <NumberInput v-model="form.count" :min="1" />

          <span></span>
          <label class="check-line"><input v-model="form.withSlash" type="checkbox" />带斜杠</label>

          <span></span>
          <label class="check-line"><input v-model="animationEnabled" type="checkbox" />启用界面动画</label>

          <span class="field-label">
            玻璃透明度
            <InfoTip text="界面上那层毛玻璃有多透。往左更实、字更好读；往右更通透、折射更明显。系统开了「减少透明度」时会自动按最实的那一端处理。" />
          </span>
          <div class="clarity-control">
            <span class="clarity-level" aria-hidden="true">低</span>
            <input
              v-model.number="glassClarity"
              class="clarity-slider"
              type="range"
              min="0"
              max="1"
              step="0.01"
              aria-label="玻璃透明度"
              :aria-valuetext="`${Math.round(glassClarity * 100)}%`"
            />
            <span class="clarity-level" aria-hidden="true">高</span>
          </div>
        </div>

        <p class="status-text">{{ status }}</p>
      </aside>

      <section class="card tab-panel">
        <div class="tab-strip">
          <button
            v-for="tab in visibleTabs"
            :key="tab"
            :class="{ active: activeTab === tab }"
            type="button"
            @click="activeTab = tab"
          >
            {{ tab }}
          </button>
        </div>

        <Transition name="tab-page" mode="out-in">
          <section :key="activeTab" class="tab-page">
            <div v-if="activeTab === '文本'" class="text-tab">
              <RichTextEditor v-model="form.displayName" :version="form.version" title="显示名称" @toast="showToast" />
              <RichTextEditor v-model="form.itemName" :version="form.version" title="物品名称" @toast="showToast" />
              <RichTextEditor v-model="form.lore" :version="form.version" multiline title="物品描述" @toast="showToast" />
            </div>

            <div v-else-if="activeTab === '附魔'" class="table-tab">
              <div class="inline-row">
                <span class="field-label">附魔<InfoTip text="输入中文、英文 ID 或缩写后按 Tab 补全；悬浮候选项可看到通俗说明。" /></span>
                <CatalogCombo v-model="enchantText" :catalog="enchantCatalog" explain placeholder="输入 耐 / unb / minecraft:unb" />
                <span class="field-label">等级<InfoTip text="附魔等级，允许高于原版常规上限，用于生成高等级物品。" /></span>
                <NumberInput v-model="enchantLevel" :min="1" />
                <button type="button" @click="addEnchant">添加</button>
                <button type="button" @click="removeEnchant">删除选中</button>
              </div>
              <table class="data-table">
                <thead><tr><th>附魔</th><th>等级</th></tr></thead>
                <tbody>
                  <tr
                    v-for="(row, index) in form.enchantments"
                    :key="index"
                    class="row-select"
                    :class="{ selected: selectedEnchantRow === index, flash: rowFlash[`enchant-${index}`] }"
                    @click="selectedEnchantRow = index"
                  >
                    <td>{{ row.id }}</td>
                    <td>{{ row.level }}</td>
                  </tr>
                </tbody>
              </table>
            </div>

            <div v-else-if="activeTab === '属性'" class="table-tab">
              <div class="inline-row attr-row">
                <span class="field-label">属性<InfoTip text="属性修饰符会改变物品持有或装备时的能力；悬浮候选项可查看作用解释。" /></span>
                <CatalogCombo v-model="attrText" :catalog="attributeCatalog" explain placeholder="属性名或 ID" />
                <span class="field-label">数值<InfoTip text="属性增减的数值。过大可能导致游戏内效果异常，请按用途调整。" /></span>
                <NumberInput v-model="attrAmount" :step="0.0001" />
                <span class="field-label">槽位<InfoTip text="限制属性在哪个装备槽或手持槽生效。任意表示不限制。" /></span>
                <CustomSelect v-model="attrSlot" :options="slotOptions" />
                <span class="field-label">运算<InfoTip text="加算是直接增减；基值乘算按基础值比例变化；总值乘算按最终值比例变化。" /></span>
                <CustomSelect v-model="attrOperation" :options="operationOptions" />
                <span class="field-label">ID<InfoTip text="属性修饰符的唯一标识。留空会自动生成，通常不需要手动填。" /></span>
                <input v-model="attrId" placeholder="留空自动生成" />
                <button type="button" @click="addAttribute">添加</button>
                <button type="button" @click="removeAttribute">删除选中</button>
              </div>
              <table class="data-table">
                <thead><tr><th>属性</th><th>数值</th><th>槽位</th><th>运算</th><th>ID</th></tr></thead>
                <tbody>
                  <tr
                    v-for="(row, index) in form.attributes"
                    :key="index"
                    class="row-select"
                    :class="{ selected: selectedAttrRow === index, flash: rowFlash[`attr-${index}`] }"
                    @click="selectedAttrRow = index"
                  >
                    <td>{{ row.type }}</td>
                    <td>{{ row.amount }}</td>
                    <td>{{ row.slot }}</td>
                    <td>{{ row.operation }}</td>
                    <td>{{ row.id }}</td>
                  </tr>
                </tbody>
              </table>
            </div>

            <div v-else-if="activeTab === '方块'" class="table-tab">
              <div class="inline-row">
                <span class="field-label">方块搜索<InfoTip text="过滤可放置 / 可破坏方块列表，可输入中文或英文 ID。" /></span>
                <input v-model="blockSearch" placeholder="搜索方块或输入英文ID" />
                <span class="field-label">方块<InfoTip text="用于 can_place_on 或 can_break / can_destroy 规则的方块 ID。" /></span>
                <CatalogCombo v-model="blockText" :catalog="filteredBlocks" placeholder="方块名或 ID" />
                <span class="field-label">类型<InfoTip text="可放置表示只能放到这些方块上；可破坏表示冒险模式可破坏这些方块；两者会同时生成。" /></span>
                <CustomSelect v-model="blockType" :options="limitTypeOptions" />
                <button type="button" @click="addBlock">添加</button>
                <button type="button" @click="removeBlock">删除选中</button>
              </div>
              <table class="data-table">
                <thead><tr><th>方块</th><th>类型</th></tr></thead>
                <tbody>
                  <tr
                    v-for="(row, index) in form.blockLimits"
                    :key="index"
                    class="row-select"
                    :class="{ selected: selectedBlockRow === index, flash: rowFlash[`block-${index}`] }"
                    @click="selectedBlockRow = index"
                  >
                    <td>{{ row.block }}</td>
                    <td>{{ row.type }}</td>
                  </tr>
                </tbody>
              </table>
            </div>

            <div v-else-if="activeTab === '基础'" class="basic-grid">
              <span class="field-label">稀有度<InfoTip text="影响物品名显示颜色和稀有度标记，不改变物品本身强度。" /></span>
              <CustomSelect v-model="form.rarity" :options="rarityOptions" />
              <span class="field-label">附魔光效<InfoTip text="强制开启或关闭附魔闪光；默认表示交给游戏按组件判断。" /></span>
              <CustomSelect v-model="form.glint" :options="glintOptions" />
              <span></span><label class="check-line"><input v-model="form.unbreakable" type="checkbox" />无法损坏<InfoTip text="物品不会因为使用而损失耐久。" /></label>
              <span v-if="supportsGlider"></span><label v-if="supportsGlider" class="check-line"><input v-model="form.glider" type="checkbox" />鞘翅飞行<InfoTip text="让物品拥有类似鞘翅的滑翔组件。" /></label>
              <span v-if="supportsDeathProtection"></span><label v-if="supportsDeathProtection" class="check-line"><input v-model="form.deathProtection" type="checkbox" />死亡保护<InfoTip text="死亡时触发保护组件，可配合死亡效果使用。" /></label>
              <span></span><label class="check-line"><input v-model="form.damageEnabled" type="checkbox" />启用当前损耗<InfoTip text="写入当前已经损失的耐久值。" /></label>
              <span class="field-label">当前损耗<InfoTip text="数值越大，物品越接近损坏。" /></span><NumberInput v-model="form.damage" :min="0" />
              <span></span><label class="check-line"><input v-model="form.maxDamageEnabled" type="checkbox" />启用最大耐久<InfoTip text="自定义物品最大耐久。" /></label>
              <span class="field-label">最大耐久<InfoTip text="物品可承受的总耐久值。" /></span><NumberInput v-model="form.maxDamage" :min="1" />
              <span></span><label class="check-line"><input v-model="form.stackEnabled" type="checkbox" />启用最大堆叠<InfoTip text="自定义物品最大堆叠数量。" /></label>
              <span class="field-label">最大堆叠<InfoTip text="通常不超过 99，实际表现以游戏版本为准。" /></span><NumberInput v-model="form.maxStackSize" :max="99" :min="1" />
              <span></span><label class="check-line"><input v-model="form.repairEnabled" type="checkbox" />启用修复消耗<InfoTip text="影响铁砧修复时的经验消耗。" /></label>
              <span class="field-label">修复消耗<InfoTip text="铁砧相关经验消耗数值。" /></span><NumberInput v-model="form.repairCost" :min="0" />
              <span v-if="supportsTooltipDisplay" class="field-label">隐藏组件<InfoTip text="用逗号分隔要隐藏在物品提示里的组件 ID。" /></span><input v-if="supportsTooltipDisplay" v-model="form.hiddenComponents" />
            </div>

            <EffectEditor
                :version="form.version"
              v-else-if="activeTab === '死亡效果'"
              v-model="form.deathEffects"
              title="死亡效果"
              @toast="showToast"
            />

            <div v-else-if="activeTab === '食物工具'" class="food-tool">
              <div class="tab-strip compact">
                <button :class="{ active: foodToolTab === '食物消耗' }" type="button" @click="foodToolTab = '食物消耗'">食物消耗</button>
                <button :class="{ active: foodToolTab === '食用效果' }" type="button" @click="foodToolTab = '食用效果'">食用效果</button>
                <button :class="{ active: foodToolTab === '工具规则' }" type="button" @click="foodToolTab = '工具规则'">工具规则</button>
              </div>

              <div v-if="foodToolTab === '食物消耗'" class="basic-grid">
                <span></span><label class="check-line"><input v-model="form.foodEnabled" type="checkbox" />启用食物<InfoTip text="让物品拥有食物组件，可恢复饥饿值和饱和度。" /></label>
                <span class="field-label">营养值<InfoTip text="恢复多少饥饿值。" /></span><NumberInput v-model="form.nutrition" :min="0" />
                <span class="field-label">饱和度<InfoTip text="影响饥饿值消耗速度，越高越耐饿。" /></span><NumberInput v-model="form.saturation" :min="0" :step="0.001" />
                <span class="field-label">总是可食用<InfoTip text="是否允许满饥饿时也能食用。" /></span><CustomSelect v-model="form.alwaysEat" :options="yesNoDefaultOptions" />
                <span></span><label class="check-line"><input v-model="form.consumableEnabled" type="checkbox" />启用消耗<InfoTip text="添加使用 / 食用耗时、声音和粒子等消耗组件。" /></label>
                <span class="field-label">消耗时间<InfoTip text="使用或食用完成所需秒数。" /></span><NumberInput v-model="form.consumeSeconds" :min="0" :step="0.001" />
                <span v-if="!legacyJava" class="field-label">消耗声音<InfoTip text="消耗完成后播放的声音 ID，例如 minecraft:item.honey_bottle.drink。" /></span><input v-if="!legacyJava" v-model="form.consumeSound" />
                <span v-if="!legacyJava" class="field-label">消耗粒子<InfoTip text="控制食用或使用时是否显示粒子。" /></span><CustomSelect v-if="!legacyJava" v-model="form.consumeParticles" :options="yesNoDefaultOptions" />
              </div>

              <EffectEditor
                :version="form.version"
                v-else-if="foodToolTab === '食用效果'"
                v-model="form.consumeEffects"
                title="食用效果"
                @toast="showToast"
              />

              <div v-else class="table-tab">
                <div class="basic-grid tool-form">
                  <span></span><label class="check-line"><input v-model="form.toolEnabled" type="checkbox" />启用工具<InfoTip text="让物品拥有工具组件，可控制挖掘速度和耐久损耗。" /></label>
                  <span class="field-label">默认挖掘速度<InfoTip text="未命中特定规则时的默认挖掘速度。" /></span><NumberInput v-model="form.defaultMiningSpeed" :min="0" :step="0.001" />
                  <span class="field-label">每方块损耗<InfoTip text="每破坏一个方块消耗多少耐久。" /></span><NumberInput v-model="form.damagePerBlock" :min="0" />
                </div>
                <div class="inline-row">
                  <span class="field-label">方块<InfoTip text="这条工具规则匹配的方块，可输入多个时用逗号分隔。" /></span>
                  <CatalogCombo v-model="toolBlock" :catalog="blockCatalog" placeholder="方块名或 ID" />
                  <span class="field-label">速度<InfoTip text="匹配这些方块时的挖掘速度。" /></span>
                  <NumberInput v-model="toolRuleSpeed" :min="0" :step="0.001" />
                  <span class="field-label">正确掉落<InfoTip text="控制该工具是否被视为能正确掉落该方块。" /></span>
                  <CustomSelect v-model="toolCorrect" :options="correctForDropsOptions" />
                  <button type="button" @click="addToolRule">添加规则</button>
                  <button type="button" @click="removeToolRule">删除选中</button>
                </div>
                <table class="data-table">
                  <thead><tr><th>方块</th><th>速度</th><th>正确掉落</th></tr></thead>
                  <tbody>
                    <tr
                      v-for="(row, index) in form.toolRules"
                      :key="index"
                      class="row-select"
                    :class="{ selected: selectedToolRow === index, flash: rowFlash[`tool-${index}`] }"
                      @click="selectedToolRow = index"
                    >
                      <td>{{ displayBlocks(row.blocks) }}</td>
                      <td>{{ row.speed }}</td>
                      <td>{{ row.correct_for_drops }}</td>
                    </tr>
                  </tbody>
                </table>
              </div>
            </div>

            <div v-else-if="activeTab === '基岩选项'" class="basic-grid">
              <span class="field-label">数据值<InfoTip text="基岩版旧式 data value，多数物品填 0。" /></span><NumberInput v-model="form.bedrockDataValue" :max="32767" :min="0" />
              <span class="field-label">物品锁<InfoTip text="锁定背包或槽位，常用于地图和服务器道具。" /></span>
              <CustomSelect v-model="form.bedrockItemLock" :options="itemLockOptions" />
              <span></span><label class="check-line"><input v-model="form.bedrockKeepOnDeath" type="checkbox" />基岩死亡保留<InfoTip text="基岩版组件：死亡后保留该物品。" /></label>
              <p class="sub-text">基岩版当前生成：基础 give、数据值、可放置、可破坏、物品锁、死亡保留</p>
            </div>
          </section>
        </Transition>
      </section>
    </section>

    <section v-show="mode === 'manual'" class="card preview-card" :class="{ flash: rowFlash.preview }">
      <label>生成结果</label>
      <textarea id="preview" v-model="preview" placeholder="点击“生成指令”后，最终指令会显示在这里。" spellcheck="false"></textarea>
      <DebugCommandButton :command="preview" :version="form.version" />
      <DeployPanel
        v-if="preview.trim() && form.version !== 'bedrock'"
        :commands="[preview]"
        :version="form.version"
        @toast="showToast"
        @update:version="form.version = $event"
      />
    </section>

    <Transition name="toast">
      <div v-if="toastText" class="toast">{{ toastText }}</div>
    </Transition>

    <ItemPickerModal
      v-model:open="itemPickerOpen"
      :catalog="itemCatalog"
      :current="form.item"
      :origin="pickBtnEl"
      :animate="animationEnabled"
      @select="selectItem"
    />

    <Transition name="modal-fade">
      <div v-if="modal.open" class="modal-overlay">
        <div :class="['modal-card', { shake: modal.error }]">
          <h2>{{ modal.title }}</h2>
          <p>{{ modal.message }}</p>
          <div class="modal-actions">
            <button class="primary-btn" type="button" @click="modal.open = false">知道了</button>
          </div>
        </div>
      </div>
    </Transition>
  </main>

  <!--
    登录弹窗提到 App 这一层来了。以前它挂在 AiPanel 里，但现在"点 AI 模式"
    这个动作本身就要弹它，而那个按钮在这儿；挂在 AiPanel 里就会出现
    「面板还没显示、弹窗却要弹」的尴尬。它自己 Teleport 到 body，
    所以放在 EULA 门禁的 v-else 分支外面也不影响层级。
  -->
  <AuthModal
    v-model:open="authModalOpen"
    :initial-mode="authModalMode"
    :origin="authModalOrigin"
    :animate="animationEnabled"
    @authed="onAuthed"
    @toast="showToast"
  />

  <!--
    余额变动通知。放在 EULA 门禁外面、和 AuthModal 平级：它自己 Teleport 到
    body，而且只要队列非空就该弹——这批消息是一次性的（服务端读到即清空），
    错过一次就永远没有了。
  -->
  <NoticeModal :notices="pendingNotices" @dismiss="pendingNotices.shift()" />

  <!-- 有新版本：固定在顶部中间，不占主界面的网格布局 -->
  <Transition name="update-bar">
    <div v-if="update && eulaAccepted" class="update-bar" role="status">
      <span>有新版本 <strong>{{ update.display }}</strong>（当前 {{ DISPLAY_VERSION }}）</span>
      <button type="button" v-if="update.canInstall" class="primary-btn" :disabled="updateProgress !== null" @click="installUpdate">
        {{ updateProgress ?? "更新并重启" }}
      </button>
      <button v-if="update.url" type="button" @click="openUpdate">发布页</button>
      <button type="button" class="update-bar-close" aria-label="关闭" @click="dismissUpdate">×</button>
    </div>
  </Transition>

  <SettingsModal
    v-model:open="settingsOpen"
    :origin="settingsBtnEl"
    :animate="animationEnabled"
    @toast="showToast"
  />

  <!--
    模板库：内置模板 + 从万灯集收藏来的。
    原来这里是个下拉框，装不下"收藏项还要能看作者、能取消收藏"这些东西。
  -->
  <Teleport to="body">
    <Transition :css="false" @enter="onTplEnter" @leave="onTplLeave">
      <div v-if="templateModalOpen" class="modal-overlay picker-overlay" @click.self="templateModalOpen = false">
        <div class="picker-scrim"></div>
        <div class="modal-card picker-card tpl-card">
          <div class="picker-brand" aria-hidden="true">
            <span class="picker-brand-label"></span>
          </div>
          <div class="picker-inner tpl-inner">
          <div class="plaza-head">
            <h2>模板库</h2>
            <button class="picker-close" type="button" aria-label="关闭" @click="templateModalOpen = false">×</button>
          </div>

          <h4 class="tpl-section">内置模板</h4>
          <div class="plaza-grid tpl-grid">
            <button
              v-for="t in builtinTemplates"
              :key="t.value"
              type="button"
              class="plaza-item"
              @click="applyBuiltinTemplate(t.value)"
            >
              <span class="plaza-item-icon">📄</span>
              <span class="plaza-item-body">
                <span class="plaza-item-title">{{ t.label }}</span>
                <span class="plaza-item-meta"><span class="plaza-tag">内置</span></span>
              </span>
            </button>
          </div>

          <h4 class="tpl-section">我收藏的</h4>
          <div v-if="favoritesLoading" class="admin-hint">正在拉取…</div>
          <div v-else-if="favoriteTemplates.length" class="plaza-grid tpl-grid">
            <button
              v-for="f in favoriteTemplates"
              :key="f.id"
              type="button"
              class="plaza-item"
              @click="useFavoriteTemplate(f.id, f.title)"
            >
              <span class="plaza-item-icon">{{ f.icon || "📄" }}</span>
              <span class="plaza-item-body">
                <span class="plaza-item-title">{{ f.title }}</span>
                <span class="plaza-item-meta">
                  <span class="plaza-tag">万灯集</span>
                  <span>{{ f.authorName }}</span>
                </span>
              </span>
            </button>
          </div>
          <p v-else class="admin-hint">
            在万灯集里点☆收藏的手动模板会出现在这儿。（没登录的话这一栏一直是空的，
            但内置模板照常能用——手动模式本来就不需要联网。）
          </p>

          </div>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped>
.operations-announcement { padding: .65rem 1rem; text-align: center; white-space: pre-line; }
</style>
