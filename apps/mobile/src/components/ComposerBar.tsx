import * as Clipboard from 'expo-clipboard';
import * as DocumentPicker from 'expo-document-picker';
import { File as FsFile } from 'expo-file-system';
import * as Haptics from 'expo-haptics';
import * as ImagePicker from 'expo-image-picker';
import { requestRecordingPermissionsAsync, setAudioModeAsync, useAudioStream, type AudioStreamBuffer } from 'expo-audio';
import React, { useEffect, useRef, useState } from 'react';
import {
  ActivityIndicator,
  Alert,
  Modal,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  TouchableOpacity,
  View,
} from 'react-native';
import {
  ArrowUp,
  Camera,
  Check,
  Cpu,
  Desktop,
  FilePlus,
  GitBranch,
  Image as ImageIcon,
  ListChecks,
  Microphone,
  Paperclip,
  Plus,
  Stop,
  Waveform,
  X,
} from 'phosphor-react-native';
import { HaruApi } from '../lib/api';
import { arrayBufferToBase64, encodePcmWavBase64 } from '../lib/audio';
import { isActiveRunStatus, shortName } from '../lib/format';
import type { AttachmentDraft } from '../lib/types';
import { getActiveConn, useAppStore } from '../store/useAppStore';
import type { HaruTheme } from '../theme/tokens';

export function ComposerBar({
  theme,
  draftKey,
  placeholder,
  projectDirOverride,
  onSubmitted,
}: {
  theme: HaruTheme;
  draftKey?: string;
  placeholder?: string;
  projectDirOverride?: string;
  onSubmitted?: () => void;
}) {
  const activeThreadId = useAppStore((s) => s.activeThreadId);
  const activeThread = useAppStore((s) => s.activeThread);
  const selectedProjectDir = useAppStore((s) => s.selectedProjectDir);
  const selectedProvider = useAppStore((s) => s.selectedProvider);
  const selectedModel = useAppStore((s) => s.selectedModel);
  const thinkingLevel = useAppStore((s) => s.thinkingLevel);
  const runMode = useAppStore((s) => s.runMode);
  const worktreeEnabled = useAppStore((s) => s.worktreeEnabled);
  const selectedDeviceId = useAppStore((s) => s.selectedDeviceId);
  const devices = useAppStore((s) => s.devices);
  const projects = useAppStore((s) => s.projects);
  const drafts = useAppStore((s) => s.drafts);
  const composerMode = useAppStore((s) => s.composerMode);
  const connState = useAppStore((s) => s.connState);

  const setDraft = useAppStore((s) => s.setDraft);
  const setModelSheetOpen = useAppStore((s) => s.setModelSheetOpen);
  const setRunMode = useAppStore((s) => s.setRunMode);
  const setWorktreeEnabled = useAppStore((s) => s.setWorktreeEnabled);
  const setSelectedDeviceId = useAppStore((s) => s.setSelectedDeviceId);
  const setSelectedProjectDir = useAppStore((s) => s.setSelectedProjectDir);
  const setComposerMode = useAppStore((s) => s.setComposerMode);
  const startNewSession = useAppStore((s) => s.startNewSession);
  const sendFollowUp = useAppStore((s) => s.sendFollowUp);
  const abortActiveRun = useAppStore((s) => s.abortActiveRun);

  const resolvedKey = draftKey || activeThreadId || '__new__';
  const text = drafts[resolvedKey] || '';
  const isActive = Boolean(activeThread && isActiveRunStatus(activeThread.status));
  const targetDir = projectDirOverride || activeThread?.project_dir || selectedProjectDir || projects[0]?.path || '';

  const [optionsOpen, setOptionsOpen] = useState(false);
  const [attachments, setAttachments] = useState<AttachmentDraft[]>([]);
  const [uploading, setUploading] = useState(false);
  const [sending, setSending] = useState(false);
  const [transcribing, setTranscribing] = useState(false);
  const [recSeconds, setRecSeconds] = useState(0);

  const chunksRef = useRef<AudioStreamBuffer[]>([]);
  const { stream, isStreaming } = useAudioStream({
    sampleRate: 16000,
    channels: 1,
    encoding: 'int16',
    onBuffer: (buf) => {
      chunksRef.current.push(buf);
    },
  });

  useEffect(() => {
    if (!isStreaming) {
      setRecSeconds(0);
      return;
    }
    const timer = setInterval(() => {
      setRecSeconds((s) => s + 1);
    }, 1000);
    return () => clearInterval(timer);
  }, [isStreaming]);

  useEffect(() => {
    setAttachments([]);
  }, [activeThreadId]);

  const activeDevice = devices.find((d) => d.id === selectedDeviceId);

  const uploadAttachment = async (filename: string, mediaType: string, base64: string) => {
    const conn = getActiveConn();
    if (!conn) {
      Alert.alert('Not connected', 'Pair with your Aleph Desktop first.');
      return;
    }
    if (!targetDir) {
      Alert.alert('Select a project', 'Pick a workspace directory first to stage attachments.');
      return;
    }
    setUploading(true);
    try {
      const staged = await HaruApi.importAttachment(conn, {
        dir: targetDir,
        filename,
        media_type: mediaType,
        data_base64: base64,
      });
      setAttachments((prev) => [...prev, staged]);
    } catch (e) {
      Alert.alert('Attachment upload failed', e instanceof Error ? e.message : 'Unable to upload file.');
    } finally {
      setUploading(false);
    }
  };

  const handlePickImage = async (useCamera: boolean) => {
    setOptionsOpen(false);
    try {
      if (useCamera) {
        const perm = await ImagePicker.requestCameraPermissionsAsync();
        if (!perm.granted) {
          Alert.alert('Camera permission required', 'Enable camera access in system settings.');
          return;
        }
      } else {
        const perm = await ImagePicker.requestMediaLibraryPermissionsAsync();
        if (!perm.granted) {
          Alert.alert('Photos permission required', 'Enable photo library access in system settings.');
          return;
        }
      }

      const res = useCamera
        ? await ImagePicker.launchCameraAsync({
            mediaTypes: ['images'],
            quality: 0.85,
            base64: true,
          })
        : await ImagePicker.launchImageLibraryAsync({
            mediaTypes: ['images'],
            quality: 0.85,
            base64: true,
          });

      if (res.canceled || !res.assets[0]) return;
      const asset = res.assets[0];
      let b64 = asset.base64 || '';
      if (!b64 && asset.uri) {
        if (Platform.OS === 'web') {
          const resp = await fetch(asset.uri);
          b64 = arrayBufferToBase64(await resp.arrayBuffer());
        } else {
          b64 = await new FsFile(asset.uri).base64();
        }
      }
      if (!b64) return;
      const filename = asset.fileName || `photo_${Date.now()}.jpg`;
      const mediaType = asset.mimeType || 'image/jpeg';
      await uploadAttachment(filename, mediaType, b64);
    } catch (e) {
      Alert.alert('Image picker error', e instanceof Error ? e.message : String(e));
    }
  };

  const handlePickDocument = async () => {
    setOptionsOpen(false);
    try {
      const res = await DocumentPicker.getDocumentAsync({
        copyToCacheDirectory: true,
        multiple: false,
      });
      if (res.canceled || !res.assets[0]) return;
      const doc = res.assets[0];
      let b64 = doc.base64 || '';
      if (!b64 && doc.uri) {
        if (Platform.OS === 'web') {
          const resp = await fetch(doc.uri);
          b64 = arrayBufferToBase64(await resp.arrayBuffer());
        } else {
          b64 = await new FsFile(doc.uri).base64();
        }
      }
      if (!b64) {
        Alert.alert('Read error', 'Could not read selected file bytes.');
        return;
      }
      await uploadAttachment(
        doc.name || `file_${Date.now()}`,
        doc.mimeType || 'application/octet-stream',
        b64
      );
    } catch (e) {
      Alert.alert('Document error', e instanceof Error ? e.message : String(e));
    }
  };

  const handlePasteClipboard = async () => {
    setOptionsOpen(false);
    try {
      const clip = await Clipboard.getStringAsync();
      if (!clip.trim()) return;
      const next = text ? `${text}\n${clip}` : clip;
      setDraft(resolvedKey, next);
    } catch {
      // ignore clipboard errors
    }
  };

  const toggleMic = async () => {
    const conn = getActiveConn();
    if (!conn) {
      Alert.alert('Not connected', 'Pair with your Aleph Desktop to use Whisper dictation.');
      return;
    }

    if (isStreaming) {
      stream.stop();
      const recorded = chunksRef.current.slice();
      chunksRef.current = [];
      if (recorded.length === 0) return;
      setTranscribing(true);
      try {
        const wav = encodePcmWavBase64(recorded, stream.sampleRate || 16000, stream.channels || 1);
        const res = await HaruApi.dictate(conn, wav.base64, 'wav', wav.sampleRate);
        if (res.text && res.text.trim()) {
          const spoken = res.text.trim();
          setDraft(resolvedKey, text.trim() ? `${text.trim()} ${spoken}` : spoken);
          void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success).catch(() => {});
        }
      } catch (e) {
        Alert.alert('Dictation failed', e instanceof Error ? e.message : 'Check desktop dictation settings.');
      } finally {
        setTranscribing(false);
      }
      return;
    }

    try {
      const perm = await requestRecordingPermissionsAsync();
      if (!perm.granted) {
        Alert.alert('Microphone permission required', 'Allow microphone access to dictate prompts.');
        return;
      }
      await setAudioModeAsync({
        allowsRecording: true,
        playsInSilentMode: true,
      });
      chunksRef.current = [];
      await stream.start();
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light).catch(() => {});
    } catch (e) {
      Alert.alert('Recording error', e instanceof Error ? e.message : 'Unable to start microphone.');
    }
  };

  const handleSend = async () => {
    const trimmed = text.trim();
    if ((!trimmed && attachments.length === 0) || sending) return;
    if (connState === 'unpaired' || !getActiveConn()) {
      Alert.alert('Host not paired', 'Pair a Aleph Desktop host first.');
      return;
    }
    setSending(true);
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium).catch(() => {});
    try {
      const sentAttachments = attachments.slice();
      setDraft(resolvedKey, '');
      setAttachments([]);
      if (activeThreadId && activeThread && !projectDirOverride) {
        await sendFollowUp({
          prompt: trimmed || 'See attached file(s).',
          attachments: sentAttachments,
        });
      } else {
        await startNewSession({
          prompt: trimmed || 'See attached file(s).',
          dir: targetDir || undefined,
          attachments: sentAttachments,
        });
      }
      onSubmitted?.();
    } catch (e) {
      setDraft(resolvedKey, trimmed);
      Alert.alert('Send failed', e instanceof Error ? e.message : 'Unable to start session.');
    } finally {
      setSending(false);
    }
  };

  const handlePrimaryPress = () => {
    if (isActive && !text.trim() && attachments.length === 0) {
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Warning).catch(() => {});
      void abortActiveRun();
      return;
    }
    void handleSend();
  };

  const canSend = text.trim().length > 0 || attachments.length > 0;
  const showStop = isActive && !canSend && !projectDirOverride;

  return (
    <View style={styles.wrap}>
      {/* Status / context strip */}
      <ScrollView
        horizontal
        showsHorizontalScrollIndicator={false}
        contentContainerStyle={styles.chipRow}
      >
        <TouchableOpacity
          onPress={() => setModelSheetOpen(true)}
          style={[
            styles.contextChip,
            { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
          ]}
        >
          <Cpu size={13} color={theme.accent} weight="bold" />
          <Text style={[styles.chipText, { color: theme.textMain }]} numberOfLines={1}>
            {selectedModel || selectedProvider || 'Default model'}
          </Text>
          {thinkingLevel && thinkingLevel !== 'none' ? (
            <Text style={[styles.chipSub, { color: theme.textDim }]}>{thinkingLevel}</Text>
          ) : null}
        </TouchableOpacity>

        {targetDir ? (
          <TouchableOpacity
            onPress={() => setOptionsOpen(true)}
            style={[
              styles.contextChip,
              { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
            ]}
          >
            <Text style={[styles.chipText, { color: theme.textMuted }]} numberOfLines={1}>
              {shortName(targetDir)}
            </Text>
          </TouchableOpacity>
        ) : null}

        {runMode === 'plan' ? (
          <TouchableOpacity
            onPress={() => setRunMode('work')}
            style={[
              styles.contextChip,
              { backgroundColor: theme.accentSoft, borderColor: theme.accentBorder },
            ]}
          >
            <ListChecks size={13} color={theme.accent} />
            <Text style={[styles.chipText, { color: theme.accent }]}>Plan mode</Text>
          </TouchableOpacity>
        ) : null}

        {worktreeEnabled ? (
          <TouchableOpacity
            onPress={() => setWorktreeEnabled(false)}
            style={[
              styles.contextChip,
              { backgroundColor: theme.accentSoft, borderColor: theme.accentBorder },
            ]}
          >
            <GitBranch size={13} color={theme.accent} />
            <Text style={[styles.chipText, { color: theme.accent }]}>Worktree</Text>
          </TouchableOpacity>
        ) : null}

        {activeDevice ? (
          <TouchableOpacity
            onPress={() => setSelectedDeviceId(null)}
            style={[
              styles.contextChip,
              { backgroundColor: theme.successSoft, borderColor: theme.success },
            ]}
          >
            <Desktop size={13} color={theme.success} />
            <Text style={[styles.chipText, { color: theme.success }]} numberOfLines={1}>
              {activeDevice.name}
            </Text>
            <X size={11} color={theme.success} />
          </TouchableOpacity>
        ) : null}

        {attachments.map((att, idx) => (
          <TouchableOpacity
            key={`${att.path}-${idx}`}
            onPress={() => setAttachments((prev) => prev.filter((_, i) => i !== idx))}
            style={[
              styles.contextChip,
              { backgroundColor: theme.bgPanel, borderColor: theme.borderStrong },
            ]}
          >
            <Paperclip size={12} color={theme.textMuted} />
            <Text style={[styles.chipText, { color: theme.textMain }]} numberOfLines={1}>
              {att.filename}
            </Text>
            <X size={11} color={theme.textDim} />
          </TouchableOpacity>
        ))}

        {uploading ? (
          <View style={[styles.contextChip, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
            <ActivityIndicator size="small" color={theme.accent} />
            <Text style={[styles.chipText, { color: theme.textDim }]}>Staging…</Text>
          </View>
        ) : null}
      </ScrollView>

      {/* Recording banner */}
      {isStreaming ? (
        <View style={[styles.recBanner, { backgroundColor: theme.errorSoft, borderColor: theme.error }]}>
          <Waveform size={15} color={theme.error} weight="bold" />
          <Text style={[styles.recText, { color: theme.error }]}>
            Listening {Math.floor(recSeconds / 60)}:{String(recSeconds % 60).padStart(2, '0')} · Tap mic to transcribe
          </Text>
        </View>
      ) : null}

      {/* Floating pill input */}
      <View
        style={[
          styles.pill,
          {
            backgroundColor: theme.bgSurface,
            borderColor: isStreaming ? theme.error : theme.borderStrong,
          },
        ]}
      >
        <TouchableOpacity
          onPress={() => {
            void Haptics.selectionAsync().catch(() => {});
            setOptionsOpen(true);
          }}
          style={[styles.plusBtn, { backgroundColor: theme.bgElevated }]}
          accessibilityLabel="Attach or configure run"
        >
          <Plus size={20} color={theme.textMain} weight="bold" />
        </TouchableOpacity>

        <TextInput
          value={text}
          onChangeText={(v) => setDraft(resolvedKey, v)}
          placeholder={
            placeholder ||
            (isActive
              ? composerMode === 'steer'
                ? 'Steer running task…'
                : 'Queue next prompt…'
              : 'Ask anything')
          }
          placeholderTextColor={theme.textDim}
          multiline
          maxLength={24000}
          style={[styles.input, { color: theme.textMain }]}
          returnKeyType="default"
        />

        {isActive && canSend && !projectDirOverride ? (
          <TouchableOpacity
            onPress={() => setComposerMode(composerMode === 'steer' ? 'queue' : 'steer')}
            style={[
              styles.modePill,
              { backgroundColor: theme.accentSoft, borderColor: theme.accentBorder },
            ]}
          >
            <Text style={[styles.modePillText, { color: theme.accent }]}>
              {composerMode === 'steer' ? 'Steer' : 'Queue'}
            </Text>
          </TouchableOpacity>
        ) : null}

        <TouchableOpacity
          onPress={() => void toggleMic()}
          disabled={transcribing}
          style={[
            styles.micBtn,
            isStreaming && { backgroundColor: theme.errorSoft },
          ]}
          accessibilityLabel="Voice dictation"
        >
          {transcribing ? (
            <ActivityIndicator size="small" color={theme.accent} />
          ) : (
            <Microphone
              size={20}
              color={isStreaming ? theme.error : theme.textMuted}
              weight={isStreaming ? 'fill' : 'regular'}
            />
          )}
        </TouchableOpacity>

        <TouchableOpacity
          onPress={handlePrimaryPress}
          disabled={!showStop && (!canSend || sending)}
          style={[
            styles.sendBtn,
            showStop
              ? { backgroundColor: theme.error }
              : canSend
                ? { backgroundColor: theme.accentFill }
                : { backgroundColor: theme.bgElevated, opacity: 0.45 },
          ]}
          accessibilityLabel={showStop ? 'Abort run' : 'Send message'}
        >
          {sending ? (
            <ActivityIndicator size="small" color="#FFFFFF" />
          ) : showStop ? (
            <Stop size={16} color="#FFFFFF" weight="fill" />
          ) : (
            <ArrowUp
              size={18}
              color={canSend ? '#FFFFFF' : theme.textDim}
              weight="bold"
            />
          )}
        </TouchableOpacity>
      </View>

      {/* Compose Options Modal */}
      <Modal
        visible={optionsOpen}
        transparent
        animationType="slide"
        onRequestClose={() => setOptionsOpen(false)}
      >
        <View style={styles.modalBackdrop}>
          <Pressable style={StyleSheet.absoluteFill} onPress={() => setOptionsOpen(false)} />
          <View
            style={[
              styles.sheet,
              { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
            ]}
          >
            <View style={styles.handle} />
            <View style={styles.sheetHeader}>
              <Text style={[styles.sheetTitle, { color: theme.textMain }]}>Compose & Context</Text>
              <TouchableOpacity
                onPress={() => setOptionsOpen(false)}
                style={[styles.closeCircle, { backgroundColor: theme.bgElevated }]}
              >
                <X size={16} color={theme.textMain} />
              </TouchableOpacity>
            </View>

            <ScrollView showsVerticalScrollIndicator={false} style={{ maxHeight: 480 }}>
              {/* Quick attachments */}
              <View style={styles.actionGrid}>
                <TouchableOpacity
                  onPress={() => void handlePickImage(false)}
                  style={[styles.actionTile, { backgroundColor: theme.bgPanel, borderColor: theme.borderSubtle }]}
                >
                  <ImageIcon size={20} color={theme.info} />
                  <Text style={[styles.actionTileText, { color: theme.textMain }]}>Photos</Text>
                </TouchableOpacity>
                <TouchableOpacity
                  onPress={() => void handlePickImage(true)}
                  style={[styles.actionTile, { backgroundColor: theme.bgPanel, borderColor: theme.borderSubtle }]}
                >
                  <Camera size={20} color={theme.success} />
                  <Text style={[styles.actionTileText, { color: theme.textMain }]}>Camera</Text>
                </TouchableOpacity>
                <TouchableOpacity
                  onPress={() => void handlePickDocument()}
                  style={[styles.actionTile, { backgroundColor: theme.bgPanel, borderColor: theme.borderSubtle }]}
                >
                  <FilePlus size={20} color={theme.accent} />
                  <Text style={[styles.actionTileText, { color: theme.textMain }]}>Files</Text>
                </TouchableOpacity>
                <TouchableOpacity
                  onPress={() => void handlePasteClipboard()}
                  style={[styles.actionTile, { backgroundColor: theme.bgPanel, borderColor: theme.borderSubtle }]}
                >
                  <Paperclip size={20} color={theme.warning} />
                  <Text style={[styles.actionTileText, { color: theme.textMain }]}>Paste</Text>
                </TouchableOpacity>
              </View>

              {/* Run mode & worktree */}
              <Text style={[styles.secLabel, { color: theme.textDim }]}>Execution</Text>
              <View style={[styles.card, { backgroundColor: theme.bgPanel, borderColor: theme.borderSubtle }]}>
                <TouchableOpacity
                  onPress={() => setRunMode(runMode === 'work' ? 'plan' : 'work')}
                  style={[styles.optRow, { borderBottomColor: theme.borderSubtle, borderBottomWidth: StyleSheet.hairlineWidth }]}
                >
                  <View style={{ flex: 1 }}>
                    <Text style={[styles.optTitle, { color: theme.textMain }]}>Plan before editing</Text>
                    <Text style={[styles.optSub, { color: theme.textDim }]}>
                      Ask Aleph to propose a plan for approval first
                    </Text>
                  </View>
                  <View
                    style={[
                      styles.togglePill,
                      { backgroundColor: runMode === 'plan' ? theme.accentFill : theme.bgElevated },
                    ]}
                  >
                    <Text style={[styles.toggleText, { color: runMode === 'plan' ? '#FFFFFF' : theme.textMuted }]}>
                      {runMode === 'plan' ? 'PLAN' : 'WORK'}
                    </Text>
                  </View>
                </TouchableOpacity>

                <TouchableOpacity
                  onPress={() => setWorktreeEnabled(!worktreeEnabled)}
                  style={styles.optRow}
                >
                  <View style={{ flex: 1 }}>
                    <Text style={[styles.optTitle, { color: theme.textMain }]}>Isolated Git worktree</Text>
                    <Text style={[styles.optSub, { color: theme.textDim }]}>
                      Run edits on a clean branch without touching HEAD
                    </Text>
                  </View>
                  <View
                    style={[
                      styles.togglePill,
                      { backgroundColor: worktreeEnabled ? theme.accentFill : theme.bgElevated },
                    ]}
                  >
                    <Text style={[styles.toggleText, { color: worktreeEnabled ? '#FFFFFF' : theme.textMuted }]}>
                      {worktreeEnabled ? 'ON' : 'OFF'}
                    </Text>
                  </View>
                </TouchableOpacity>
              </View>

              {/* Project Picker */}
              {!activeThreadId && projects.length > 0 ? (
                <>
                  <Text style={[styles.secLabel, { color: theme.textDim }]}>Desktop Workspace</Text>
                  <View style={[styles.card, { backgroundColor: theme.bgPanel, borderColor: theme.borderSubtle }]}>
                    {projects.map((p, idx) => {
                      const active = p.path === targetDir;
                      return (
                        <TouchableOpacity
                          key={p.id}
                          onPress={() => {
                            setSelectedProjectDir(p.path);
                            setOptionsOpen(false);
                          }}
                          style={[
                            styles.optRow,
                            idx < projects.length - 1 && {
                              borderBottomColor: theme.borderSubtle,
                              borderBottomWidth: StyleSheet.hairlineWidth,
                            },
                          ]}
                        >
                          <View style={{ flex: 1 }}>
                            <Text style={[styles.optTitle, { color: theme.textMain }]}>{p.name}</Text>
                            <Text style={[styles.optSub, { color: theme.textDim }]} numberOfLines={1}>
                              {p.path}
                            </Text>
                          </View>
                          {active ? <Check size={16} color={theme.accent} weight="bold" /> : null}
                        </TouchableOpacity>
                      );
                    })}
                  </View>
                </>
              ) : null}

              {/* Connected SSH device target */}
              {devices.length > 0 ? (
                <>
                  <Text style={[styles.secLabel, { color: theme.textDim }]}>Target Connected Device (SSH)</Text>
                  <View style={[styles.card, { backgroundColor: theme.bgPanel, borderColor: theme.borderSubtle }]}>
                    <TouchableOpacity
                      onPress={() => setSelectedDeviceId(null)}
                      style={[styles.optRow, { borderBottomColor: theme.borderSubtle, borderBottomWidth: StyleSheet.hairlineWidth }]}
                    >
                      <Text style={[styles.optTitle, { color: theme.textMain, flex: 1 }]}>Local Desktop Only</Text>
                      {!selectedDeviceId ? <Check size={16} color={theme.accent} weight="bold" /> : null}
                    </TouchableOpacity>
                    {devices.map((d, idx) => {
                      const active = selectedDeviceId === d.id;
                      return (
                        <TouchableOpacity
                          key={d.id}
                          onPress={() => setSelectedDeviceId(active ? null : d.id)}
                          style={[
                            styles.optRow,
                            idx < devices.length - 1 && {
                              borderBottomColor: theme.borderSubtle,
                              borderBottomWidth: StyleSheet.hairlineWidth,
                            },
                          ]}
                        >
                          <View style={{ flex: 1 }}>
                            <Text style={[styles.optTitle, { color: theme.textMain }]}>{d.name}</Text>
                            <Text style={[styles.optSub, { color: theme.textDim }]}>
                              {d.username}@{d.host}:{d.port}
                            </Text>
                          </View>
                          {active ? <Check size={16} color={theme.success} weight="bold" /> : null}
                        </TouchableOpacity>
                      );
                    })}
                  </View>
                </>
              ) : null}
            </ScrollView>
          </View>
        </View>
      </Modal>
    </View>
  );
}

const styles = StyleSheet.create({
  wrap: {
    paddingHorizontal: 14,
    paddingTop: 4,
    paddingBottom: 8,
    gap: 8,
  },
  chipRow: {
    gap: 7,
    paddingHorizontal: 2,
  },
  contextChip: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 5,
    borderWidth: 1,
    borderRadius: 999,
    paddingHorizontal: 10,
    paddingVertical: 5,
    maxWidth: 190,
  },
  chipText: {
    fontSize: 12,
    fontWeight: '600',
  },
  chipSub: {
    fontSize: 11,
  },
  recBanner: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
    borderWidth: 1,
    borderRadius: 12,
    paddingHorizontal: 12,
    paddingVertical: 7,
  },
  recText: {
    fontSize: 12,
    fontWeight: '600',
  },
  pill: {
    flexDirection: 'row',
    alignItems: 'flex-end',
    borderRadius: 28,
    borderWidth: 1,
    paddingLeft: 7,
    paddingRight: 7,
    paddingVertical: 6,
    gap: 6,
    minHeight: 50,
  },
  plusBtn: {
    width: 36,
    height: 36,
    borderRadius: 18,
    alignItems: 'center',
    justifyContent: 'center',
  },
  input: {
    flex: 1,
    fontSize: 15.5,
    lineHeight: 21,
    maxHeight: 132,
    paddingTop: Platform.OS === 'ios' ? 7 : 6,
    paddingBottom: Platform.OS === 'ios' ? 7 : 6,
    paddingHorizontal: 4,
  },
  modePill: {
    borderWidth: 1,
    borderRadius: 999,
    paddingHorizontal: 9,
    paddingVertical: 5,
    marginBottom: 4,
  },
  modePillText: {
    fontSize: 11,
    fontWeight: '700',
  },
  micBtn: {
    width: 34,
    height: 36,
    borderRadius: 18,
    alignItems: 'center',
    justifyContent: 'center',
  },
  sendBtn: {
    width: 36,
    height: 36,
    borderRadius: 18,
    alignItems: 'center',
    justifyContent: 'center',
  },
  modalBackdrop: {
    flex: 1,
    backgroundColor: 'rgba(0,0,0,0.58)',
    justifyContent: 'flex-end',
  },
  sheet: {
    borderTopLeftRadius: 24,
    borderTopRightRadius: 24,
    borderTopWidth: 1,
    paddingHorizontal: 16,
    paddingTop: 10,
    paddingBottom: 28,
  },
  handle: {
    width: 38,
    height: 4,
    borderRadius: 2,
    backgroundColor: 'rgba(128,128,128,0.45)',
    alignSelf: 'center',
    marginBottom: 12,
  },
  sheetHeader: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    marginBottom: 14,
  },
  sheetTitle: {
    fontSize: 18,
    fontWeight: '700',
  },
  closeCircle: {
    width: 32,
    height: 32,
    borderRadius: 16,
    alignItems: 'center',
    justifyContent: 'center',
  },
  actionGrid: {
    flexDirection: 'row',
    gap: 10,
    marginBottom: 14,
  },
  actionTile: {
    flex: 1,
    borderWidth: 1,
    borderRadius: 14,
    paddingVertical: 14,
    alignItems: 'center',
    gap: 6,
  },
  actionTileText: {
    fontSize: 12,
    fontWeight: '600',
  },
  secLabel: {
    fontSize: 11.5,
    fontWeight: '700',
    textTransform: 'uppercase',
    letterSpacing: 0.6,
    marginTop: 8,
    marginBottom: 7,
    marginLeft: 4,
  },
  card: {
    borderWidth: 1,
    borderRadius: 16,
    overflow: 'hidden',
    marginBottom: 10,
  },
  optRow: {
    flexDirection: 'row',
    alignItems: 'center',
    paddingHorizontal: 14,
    paddingVertical: 12,
    gap: 10,
  },
  optTitle: {
    fontSize: 14.5,
    fontWeight: '600',
  },
  optSub: {
    fontSize: 12,
    marginTop: 2,
  },
  togglePill: {
    borderRadius: 999,
    paddingHorizontal: 10,
    paddingVertical: 4,
  },
  toggleText: {
    fontSize: 11,
    fontWeight: '700',
  },
});
