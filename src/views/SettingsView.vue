<template>
  <v-layout class="settings-container">
    <!-- 自定义标题栏 -->
    <TitleBar title="设置" show-back @back="goBack" />

    <!-- 主内容区域 -->
    <v-main class="bg-background pt-10">
      <v-container class="py-6 px-4" style="max-width: 800px;">
        <v-card variant="flat" color="surface" class="rounded-xl border">
          <v-list class="bg-transparent pa-2">
            <!-- Server酱配置 -->
            <v-list-subheader class="text-primary font-weight-bold">通知推送</v-list-subheader>
            
            <v-list-item class="px-4 py-2">
              <div class="text-caption font-weight-bold mb-1 ml-1 text-medium-emphasis">Server酱域名</div>
              <v-text-field
                v-model="settings.serverchanDomain"
                placeholder="https://sctapi.ftqq.com"
                variant="outlined"
                color="primary"
                density="compact"
                hide-details
                bg-color="surface"
                class="mb-4"
                @blur="saveSettings"
              >
              </v-text-field>
              
              <div class="text-caption font-weight-bold mb-1 ml-1 text-medium-emphasis">Server酱 SendKey</div>
              <v-text-field
                v-model="settings.serverchanSendkey" 
                placeholder="请输入 SendKey" 
                variant="outlined" 
                color="primary"
                density="compact"
                hide-details
                bg-color="surface"
                @blur="saveSettings"
              >
                <template #append-inner>
                  <v-btn size="small" variant="text" color="primary" :loading="testing" @click="testConnection">测试</v-btn>
                </template>
              </v-text-field>
            </v-list-item>

            <v-divider class="my-2"></v-divider>

            <!-- 系统设置 -->
            <v-list-subheader class="text-primary font-weight-bold">系统</v-list-subheader>
            
            <v-list-item class="px-4 py-2" :disabled="autoStartBusy" @click="toggleAutoStart">
              <template #prepend>
                <v-avatar color="secondary-container" size="40" class="mr-3">
                  <v-icon color="secondary">mdi-power</v-icon>
                </v-avatar>
              </template>
              <v-list-item-title class="font-weight-medium">开机自启动</v-list-item-title>
              <v-list-item-subtitle v-if="autoStartEnabled === null">
                {{ autoStartBusy ? "正在检查系统启动项…" : "无法读取启动项，点击重试" }}
              </v-list-item-subtitle>
              <v-list-item-subtitle v-else-if="settings.autoStart && !autoStartEnabled" class="text-warning">
                自启未生效，可重新开启
              </v-list-item-subtitle>
              <v-list-item-subtitle v-else>登录系统后自动运行</v-list-item-subtitle>
              <template #append>
                <v-switch
                  v-if="autoStartEnabled !== null"
                  :model-value="autoStartEnabled" :disabled="autoStartBusy"
                  color="primary" hide-details aria-label="开机自启动"
                  @update:model-value="toggleAutoStart" @click.stop
                ></v-switch>
              </template>
            </v-list-item>

            <v-list-item class="px-4 py-2">
              <template #prepend>
                <v-avatar color="secondary-container" size="40" class="mr-3">
                  <v-icon color="secondary">mdi-clock-outline</v-icon>
                </v-avatar>
              </template>
              <v-list-item-title class="font-weight-medium">默认延迟时间</v-list-item-title>
              <v-list-item-subtitle>提醒推迟时的默认时长</v-list-item-subtitle>
              <template #append>
                <v-select
                  v-model="settings.defaultSnoozeInterval"
                  :items="snoozeOptions"
                  variant="outlined"
                  density="compact"
                  color="primary"
                  hide-details
                  bg-color="surface-container-low"
                  style="width: 120px"
                  @update:model-value="saveSettings"
                ></v-select>
              </template>
            </v-list-item>

            <v-divider class="my-2"></v-divider>

            <v-list-subheader class="text-primary font-weight-bold">提醒迁移</v-list-subheader>
            <div class="px-4 pt-1 pb-3">
              <p class="text-body-2 text-on-surface-variant mb-3">
                将 JSON 文件复制到新电脑后导入。已有提醒会跳过，曾删除的提醒会恢复。
              </p>
              <div class="transfer-actions">
                <v-btn
                  variant="tonal" color="on-primary-container" prepend-icon="mdi-export-variant"
                  :loading="transferring === 'export'" :disabled="!!transferring"
                  @click="transfer('export')"
                >导出提醒</v-btn>
                <v-btn
                  variant="outlined" color="on-primary-container" prepend-icon="mdi-import"
                  :loading="transferring === 'import'" :disabled="!!transferring"
                  @click="transfer('import')"
                >导入提醒</v-btn>
              </div>
              <p class="text-caption text-medium-emphasis mt-3">
                文件含明文提醒内容，不含操作日志和 Server酱密钥。请妥善保管。
              </p>
            </div>

            <v-divider class="my-2"></v-divider>

            <!-- 关于 -->
            <v-list-subheader class="text-primary font-weight-bold">关于</v-list-subheader>
            <v-list-item class="px-4 py-2">
              <template #prepend>
                <v-avatar color="surface-variant" size="40" class="mr-3">
                  <v-icon color="on-surface-variant">mdi-information-outline</v-icon>
                </v-avatar>
              </template>
              <v-list-item-title class="font-weight-medium">版本信息</v-list-item-title>
              <v-list-item-subtitle>当前版本 v0.2.1</v-list-item-subtitle>
            </v-list-item>
          </v-list>
        </v-card>
      </v-container>
    </v-main>

    <!-- Snackbar -->
    <v-snackbar v-model="snackbar.show" :color="snackbar.color" location="bottom" rounded="lg">
      {{ snackbar.text }}
    </v-snackbar>
  </v-layout>
</template>

<script setup lang="ts">
import { ref, reactive, onMounted, onUnmounted } from "vue";
import { useRouter } from "vue-router";
import { useSettingsStore } from "../stores/settings";
import { useReminderStore } from "../stores/reminder";
import { exportReminders, importReminders } from "../services/reminder";
import { getAutoStart } from "../services/settings";
import TitleBar from "../components/common/TitleBar.vue";

const router = useRouter();
const settingsStore = useSettingsStore();
const reminderStore = useReminderStore();
const transferring = ref<"export" | "import" | null>(null);
const autoStartEnabled = ref<boolean | null>(null);
const autoStartBusy = ref(false);

const settings = reactive({
  serverchanDomain: "",
  serverchanSendkey: "",
  autoStart: false,
  defaultSnoozeInterval: 5,
});

const testing = ref(false);
const snackbar = reactive({
  show: false,
  text: "",
  color: "success",
});

const snoozeOptions = [5, 10, 15, 30, 60];

onMounted(async () => {
  window.addEventListener("focus", refreshAutoStart);
  await Promise.all([settingsStore.loadSettings(), refreshAutoStart()]);
  Object.assign(settings, settingsStore.settings);
});

onUnmounted(() => window.removeEventListener("focus", refreshAutoStart));

function goBack() {
  router.push("/");
}

async function transfer(action: "export" | "import") {
  if (transferring.value) return;
  transferring.value = action;
  try {
    if (action === "export") {
      const count = await exportReminders();
      if (count !== null) showSnackbar(`已导出 ${count} 条提醒`, "success");
    } else {
      const result = await importReminders();
      if (!result) return;
      if (result.imported) await reminderStore.loadReminders();
      showSnackbar(`已导入 ${result.imported} 条，跳过 ${result.skipped} 条重复提醒`, "success");
    }
  } catch (error) {
    showSnackbar(String(error), "error");
  } finally {
    transferring.value = null;
  }
}

async function refreshAutoStart() {
  if (autoStartBusy.value) return;
  autoStartBusy.value = true;
  try {
    autoStartEnabled.value = await getAutoStart();
  } catch (error) {
    autoStartEnabled.value = null;
    console.error("Failed to read auto start:", error);
  } finally {
    autoStartBusy.value = false;
  }
}

async function testConnection() {
  if (!settings.serverchanSendkey) {
    showSnackbar("请输入 SendKey", "error");
    return;
  }

  testing.value = true;
  try {
    await settingsStore.testServerchan(settings.serverchanDomain || undefined, settings.serverchanSendkey);
    showSnackbar("测试成功！", "success");
  } catch (error) {
    showSnackbar("测试失败，请检查配置", "error");
  } finally {
    testing.value = false;
  }
}

async function toggleAutoStart() {
  if (autoStartBusy.value || settingsStore.loading) return;
  if (autoStartEnabled.value === null) return refreshAutoStart();
  const enabled = !autoStartEnabled.value;
  autoStartBusy.value = true;
  try {
    await settingsStore.setAutoStart(enabled);
    settings.autoStart = enabled;
    autoStartEnabled.value = enabled;
    return;
  } catch (error) {
    showSnackbar(`更新开机自启动失败：${error}`, "error");
  } finally {
    autoStartBusy.value = false;
  }
  await refreshAutoStart();
}

async function saveSettings() {
  try {
    await settingsStore.updateSettings({
      serverchanDomain: settings.serverchanDomain || undefined,
      serverchanSendkey: settings.serverchanSendkey || undefined,
      autoStart: settings.autoStart,
      defaultSnoozeInterval: settings.defaultSnoozeInterval,
    });
  } catch (error) {
    console.error("Failed to save settings:", error);
  }
}

function showSnackbar(text: string, color: string) {
  snackbar.text = text;
  snackbar.color = color;
  snackbar.show = true;
}
</script>

<style scoped>
.settings-container {
  height: 100vh;
}

.settings-container :deep(.v-main) {
  overflow-y: auto;
}

.transfer-actions {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(120px, 1fr));
  gap: 12px;
}
</style>
