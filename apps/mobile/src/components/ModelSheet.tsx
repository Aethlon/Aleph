import * as Haptics from 'expo-haptics';
import React, { useEffect, useState } from 'react';
import {
  Modal,
  Pressable,
  ScrollView,
  StyleSheet,
  Switch,
  Text,
  TouchableOpacity,
  View,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import {
  CaretRight,
  Check,
  Desktop,
  GitBranch,
  HardDrives,
  SlidersHorizontal,
  X,
} from 'phosphor-react-native';
import { useAppStore } from '../store/useAppStore';
import type { HaruTheme } from '../theme/tokens';

const EFFORT_LEVELS = ['off', 'low', 'medium', 'high'] as const;

export function ModelSheet({ theme }: { theme: HaruTheme }) {
  const insets = useSafeAreaInsets();
  const visible = useAppStore((s) => s.modelSheetOpen);
  const setVisible = useAppStore((s) => s.setModelSheetOpen);
  const providers = useAppStore((s) => s.providers);
  const providerModels = useAppStore((s) => s.providerModels);
  const loadModelsForProvider = useAppStore((s) => s.loadModelsForProvider);
  const selectedProvider = useAppStore((s) => s.selectedProvider);
  const selectedModel = useAppStore((s) => s.selectedModel);
  const thinkingLevel = useAppStore((s) => s.thinkingLevel);
  const setModelSelection = useAppStore((s) => s.setModelSelection);
  const runMode = useAppStore((s) => s.runMode);
  const setRunMode = useAppStore((s) => s.setRunMode);
  const worktreeEnabled = useAppStore((s) => s.worktreeEnabled);
  const setWorktreeEnabled = useAppStore((s) => s.setWorktreeEnabled);
  const devices = useAppStore((s) => s.devices);
  const selectedDeviceId = useAppStore((s) => s.selectedDeviceId);
  const setSelectedDeviceId = useAppStore((s) => s.setSelectedDeviceId);

  const readyProviders = providers.filter((p) => p.has_key);
  const [activeTabProvider, setActiveTabProvider] = useState<string>(
    selectedProvider || readyProviders[0]?.provider || '',
  );

  useEffect(() => {
    if (!visible) return;
    const target = selectedProvider || readyProviders[0]?.provider || '';
    setActiveTabProvider(target);
    if (target) void loadModelsForProvider(target);
  }, [visible, selectedProvider]);

  const models = providerModels[activeTabProvider] || [];
  const activeProvRecord = providers.find((p) => p.provider === activeTabProvider);
  const effortValue = (thinkingLevel || 'medium').toLowerCase();

  const cycleEffort = () => {
    void Haptics.selectionAsync().catch(() => {});
    const idx = EFFORT_LEVELS.indexOf(effortValue as (typeof EFFORT_LEVELS)[number]);
    const next = EFFORT_LEVELS[(idx + 1) % EFFORT_LEVELS.length];
    setModelSelection(selectedProvider, selectedModel, next === 'off' ? null : next);
  };

  return (
    <Modal visible={visible} transparent animationType="slide" onRequestClose={() => setVisible(false)}>
      <View style={styles.wrap}>
        <Pressable style={styles.backdrop} onPress={() => setVisible(false)} />
        <View
          style={[
            styles.sheet,
            {
              backgroundColor: theme.bgPanel,
              borderColor: theme.borderSubtle,
              paddingBottom: Math.max(20, insets.bottom + 12),
            },
          ]}
        >
          <View style={[styles.grabber, { backgroundColor: theme.borderStrong }]} />

          <View style={styles.header}>
            <TouchableOpacity
              onPress={() => setVisible(false)}
              style={[styles.closeBtn, { backgroundColor: theme.bgElevated }]}
              accessibilityLabel="Close model picker"
            >
              <X size={18} color={theme.textMain} weight="bold" />
            </TouchableOpacity>
            <Text style={[styles.title, { color: theme.textMain }]}>Model & Target</Text>
            <View style={{ width: 38 }} />
          </View>

          <ScrollView style={styles.scroll} contentContainerStyle={styles.scrollContent}>
            {readyProviders.length > 0 && (
              <ScrollView
                horizontal
                showsHorizontalScrollIndicator={false}
                contentContainerStyle={styles.providerRow}
              >
                {readyProviders.map((prov) => {
                  const active = prov.provider === activeTabProvider;
                  return (
                    <TouchableOpacity
                      key={prov.provider}
                      onPress={() => {
                        setActiveTabProvider(prov.provider);
                        void loadModelsForProvider(prov.provider);
                      }}
                      style={[
                        styles.providerChip,
                        {
                          backgroundColor: active ? theme.accentSoft : theme.bgSurface,
                          borderColor: active ? theme.accentBorder : theme.borderSubtle,
                        },
                      ]}
                    >
                      <Text
                        style={{
                          color: active ? theme.accent : theme.textMuted,
                          fontSize: 13,
                          fontWeight: '600',
                        }}
                      >
                        {prov.provider}
                      </Text>
                    </TouchableOpacity>
                  );
                })}
              </ScrollView>
            )}

            <View style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
              {models.length === 0 ? (
                <View style={styles.emptyModels}>
                  <Text style={{ color: theme.textDim, fontSize: 13.5 }}>
                    {activeTabProvider
                      ? `Using ${activeProvRecord?.model || 'default model'} on ${activeTabProvider}`
                      : 'No model providers configured on desktop yet.'}
                  </Text>
                </View>
              ) : (
                models.slice(0, 20).map((m, idx) => {
                  const isSelected =
                    selectedProvider === activeTabProvider && selectedModel === m.id;
                  return (
                    <TouchableOpacity
                      key={m.id}
                      onPress={() => {
                        void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light).catch(() => {});
                        setModelSelection(activeTabProvider, m.id);
                        setVisible(false);
                      }}
                      style={[
                        styles.modelRow,
                        idx > 0 && { borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: theme.borderSubtle },
                      ]}
                    >
                      <View style={{ flex: 1, gap: 2 }}>
                        <View style={styles.modelHead}>
                          <Text style={{ color: theme.textMain, fontSize: 15.5, fontWeight: '600' }}>
                            {m.name || m.id}
                          </Text>
                          {m.context ? (
                            <View style={[styles.ctxBadge, { backgroundColor: theme.accentSoft }]}>
                              <Text style={{ color: theme.accent, fontSize: 11, fontWeight: '600' }}>
                                {Math.round(m.context / 1000)}k
                              </Text>
                            </View>
                          ) : null}
                        </View>
                        <Text style={{ color: theme.textDim, fontSize: 12.5 }} numberOfLines={1}>
                          {m.id}
                        </Text>
                      </View>
                      {isSelected && <Check size={18} color={theme.accent} weight="bold" />}
                    </TouchableOpacity>
                  );
                })
              )}
            </View>

            <TouchableOpacity
              onPress={cycleEffort}
              style={[styles.cardRow, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
            >
              <View style={styles.rowLeft}>
                <SlidersHorizontal size={18} color={theme.accent} />
                <Text style={{ color: theme.textMain, fontSize: 15, fontWeight: '500' }}>Effort</Text>
              </View>
              <View style={styles.rowRight}>
                <Text style={{ color: theme.textMuted, fontSize: 14, textTransform: 'capitalize' }}>
                  {thinkingLevel || 'Off'}
                </Text>
                <CaretRight size={16} color={theme.textDim} />
              </View>
            </TouchableOpacity>

            <View style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
              <View style={styles.switchRow}>
                <View style={styles.rowLeft}>
                  <GitBranch size={18} color={theme.textMuted} />
                  <View>
                    <Text style={{ color: theme.textMain, fontSize: 15, fontWeight: '500' }}>
                      Isolated worktree
                    </Text>
                    <Text style={{ color: theme.textDim, fontSize: 12 }}>
                      Run new sessions on a clean git worktree
                    </Text>
                  </View>
                </View>
                <Switch
                  value={worktreeEnabled}
                  onValueChange={setWorktreeEnabled}
                  trackColor={{ false: theme.bgElevated, true: theme.accentFill }}
                />
              </View>

              <View
                style={[
                  styles.switchRow,
                  { borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: theme.borderSubtle },
                ]}
              >
                <View>
                  <Text style={{ color: theme.textMain, fontSize: 15, fontWeight: '500' }}>
                    Execution mode
                  </Text>
                  <Text style={{ color: theme.textDim, fontSize: 12 }}>
                    {runMode === 'plan' ? 'Draft & approve plan first' : 'Build & edit directly'}
                  </Text>
                </View>
                <View style={[styles.modeGroup, { backgroundColor: theme.bgElevated }]}>
                  {(['work', 'plan'] as const).map((m) => {
                    const active = runMode === m;
                    return (
                      <TouchableOpacity
                        key={m}
                        onPress={() => setRunMode(m)}
                        style={[
                          styles.modePill,
                          active && { backgroundColor: theme.accentFill },
                        ]}
                      >
                        <Text
                          style={{
                            color: active ? theme.accentFg : theme.textMuted,
                            fontSize: 12.5,
                            fontWeight: '600',
                            textTransform: 'capitalize',
                          }}
                        >
                          {m}
                        </Text>
                      </TouchableOpacity>
                    );
                  })}
                </View>
              </View>
            </View>

            <View style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
              <View style={styles.sectionPad}>
                <Text style={{ color: theme.textDim, fontSize: 11.5, fontWeight: '700', letterSpacing: 0.7 }}>
                  TARGET DEVICE (CONNECTED TO DESKTOP)
                </Text>
              </View>
              <TouchableOpacity
                onPress={() => setSelectedDeviceId(null)}
                style={[styles.modelRow, { borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: theme.borderSubtle }]}
              >
                <View style={styles.rowLeft}>
                  <Desktop size={18} color={theme.textMuted} />
                  <Text style={{ color: theme.textMain, fontSize: 14.5, fontWeight: '500' }}>
                    Desktop host (local checkout)
                  </Text>
                </View>
                {selectedDeviceId === null && <Check size={17} color={theme.accent} weight="bold" />}
              </TouchableOpacity>

              {devices.map((dev) => {
                const active = selectedDeviceId === dev.id;
                return (
                  <TouchableOpacity
                    key={dev.id}
                    onPress={() => setSelectedDeviceId(dev.id)}
                    style={[styles.modelRow, { borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: theme.borderSubtle }]}
                  >
                    <View style={[styles.rowLeft, { flex: 1 }]}>
                      <HardDrives size={18} color={theme.tiles.devices} />
                      <View style={{ flex: 1 }}>
                        <Text style={{ color: theme.textMain, fontSize: 14.5, fontWeight: '500' }}>
                          {dev.name}
                        </Text>
                        <Text style={{ color: theme.textDim, fontSize: 12 }} numberOfLines={1}>
                          {dev.username}@{dev.host}:{dev.port}
                        </Text>
                      </View>
                    </View>
                    {active && <Check size={17} color={theme.accent} weight="bold" />}
                  </TouchableOpacity>
                );
              })}
            </View>
          </ScrollView>
        </View>
      </View>
    </Modal>
  );
}

const styles = StyleSheet.create({
  wrap: {
    flex: 1,
    justifyContent: 'flex-end',
  },
  backdrop: {
    ...StyleSheet.absoluteFill,
    backgroundColor: 'rgba(0, 0, 0, 0.55)',
  },
  sheet: {
    maxHeight: '86%',
    borderTopLeftRadius: 28,
    borderTopRightRadius: 28,
    borderWidth: 1,
    borderBottomWidth: 0,
    paddingHorizontal: 16,
    paddingTop: 10,
  },
  grabber: {
    alignSelf: 'center',
    width: 38,
    height: 4,
    borderRadius: 99,
    marginBottom: 10,
  },
  header: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    marginBottom: 12,
  },
  closeBtn: {
    width: 38,
    height: 38,
    borderRadius: 19,
    alignItems: 'center',
    justifyContent: 'center',
  },
  title: {
    fontSize: 17,
    fontWeight: '700',
  },
  scroll: {
    maxHeight: 540,
  },
  scrollContent: {
    gap: 12,
    paddingBottom: 16,
  },
  providerRow: {
    gap: 8,
    paddingVertical: 2,
  },
  providerChip: {
    paddingHorizontal: 14,
    paddingVertical: 8,
    borderRadius: 99,
    borderWidth: 1,
  },
  card: {
    borderRadius: 18,
    borderWidth: 1,
    overflow: 'hidden',
  },
  emptyModels: {
    padding: 16,
  },
  modelRow: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    paddingHorizontal: 16,
    paddingVertical: 14,
    gap: 12,
  },
  modelHead: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
  },
  ctxBadge: {
    paddingHorizontal: 7,
    paddingVertical: 2,
    borderRadius: 6,
  },
  cardRow: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    borderRadius: 18,
    borderWidth: 1,
    paddingHorizontal: 16,
    paddingVertical: 15,
  },
  rowLeft: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 10,
  },
  rowRight: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 6,
  },
  switchRow: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    paddingHorizontal: 16,
    paddingVertical: 13,
    gap: 12,
  },
  modeGroup: {
    flexDirection: 'row',
    borderRadius: 99,
    padding: 3,
    gap: 2,
  },
  modePill: {
    paddingHorizontal: 12,
    paddingVertical: 6,
    borderRadius: 99,
  },
  sectionPad: {
    paddingHorizontal: 16,
    paddingVertical: 11,
  },
});
