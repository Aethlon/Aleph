import * as Haptics from 'expo-haptics';
import { useRouter } from 'expo-router';
import React, { useState } from 'react';
import {
  ActivityIndicator,
  Alert,
  Modal,
  ScrollView,
  StyleSheet,
  Text,
  TouchableOpacity,
  View,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import {
  ArrowLeft,
  CaretRight,
  ChatCircle,
  CheckCircle,
  Database,
  FileText,
  Folder,
  HardDrives,
  PlugsConnected,
  Terminal,
  WarningCircle,
  X,
} from 'phosphor-react-native';
import { HaruApi } from '../src/lib/api';
import { formatBytes } from '../src/lib/format';
import type { RemoteServer, SftpEntry, SftpFileText } from '../src/lib/types';
import { getActiveConn, useAppStore } from '../src/store/useAppStore';
import { useThemePreference } from '../src/theme/tokens';

export default function DevicesScreen() {
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const themeMode = useAppStore((s) => s.themeMode);
  const theme = useThemePreference(themeMode);

  const devices = useAppStore((s) => s.devices);
  const forwards = useAppStore((s) => s.forwards);
  const ports = useAppStore((s) => s.ports);
  const databases = useAppStore((s) => s.databases);
  const setSelectedDeviceId = useAppStore((s) => s.setSelectedDeviceId);
  const clearActiveThread = useAppStore((s) => s.clearActiveThread);
  const refreshAll = useAppStore((s) => s.refreshAll);

  const [testingId, setTestingId] = useState<string | null>(null);
  const [sftpServer, setSftpServer] = useState<RemoteServer | null>(null);
  const [sftpPath, setSftpPath] = useState('.');
  const [sftpEntries, setSftpEntries] = useState<SftpEntry[]>([]);
  const [loadingSftp, setLoadingSftp] = useState(false);
  const [previewFile, setPreviewFile] = useState<SftpFileText | null>(null);

  const runTest = async (server: RemoteServer) => {
    const conn = getActiveConn();
    if (!conn || testingId) return;
    setTestingId(server.id);
    try {
      const res = await HaruApi.testDevice(conn, server.id);
      void Haptics.notificationAsync(
        res.ok ? Haptics.NotificationFeedbackType.Success : Haptics.NotificationFeedbackType.Error
      ).catch(() => {});
      Alert.alert(
        res.ok ? 'SSH Reachable' : 'SSH Test Failed',
        `${server.name}: ${res.detail}${res.latency_ms ? ` (${res.latency_ms} ms)` : ''}`
      );
      await refreshAll();
    } catch (e) {
      Alert.alert('Test error', e instanceof Error ? e.message : String(e));
    } finally {
      setTestingId(null);
    }
  };

  const openSftp = async (server: RemoteServer, path = '.') => {
    const conn = getActiveConn();
    if (!conn) return;
    setSftpServer(server);
    setSftpPath(path);
    setLoadingSftp(true);
    try {
      const res = await HaruApi.sftpList(conn, server.id, path);
      setSftpEntries(res.entries || []);
    } catch (e) {
      Alert.alert('SFTP Error', e instanceof Error ? e.message : String(e));
    } finally {
      setLoadingSftp(false);
    }
  };

  const readSftpFile = async (entry: SftpEntry) => {
    const conn = getActiveConn();
    if (!conn || !sftpServer) return;
    setLoadingSftp(true);
    try {
      const file = await HaruApi.sftpRead(conn, sftpServer.id, entry.path);
      if (file.binary) {
        Alert.alert('Binary file', `${entry.name} (${formatBytes(file.size_bytes)}) cannot be previewed as text.`);
      } else {
        setPreviewFile(file);
      }
    } catch (e) {
      Alert.alert('Read failed', e instanceof Error ? e.message : String(e));
    } finally {
      setLoadingSftp(false);
    }
  };

  const parentPath = (p: string) => {
    if (!p || p === '.' || p === '/') return '.';
    const parts = p.split('/').filter(Boolean);
    parts.pop();
    return parts.length ? (p.startsWith('/') ? `/${parts.join('/')}` : parts.join('/')) : '.';
  };

  return (
    <View style={[styles.container, { backgroundColor: theme.bgDeep, paddingTop: Math.max(10, insets.top + 4) }]}>
      <View style={styles.header}>
        <TouchableOpacity
          onPress={() => router.back()}
          style={[styles.backBtn, { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle }]}
        >
          <ArrowLeft size={18} color={theme.textMain} />
        </TouchableOpacity>
        <Text style={[styles.title, { color: theme.textMain }]}>Connected Devices</Text>
        <View style={{ width: 40 }} />
      </View>

      <ScrollView contentContainerStyle={[styles.scroll, { paddingBottom: insets.bottom + 24 }]}>
        {/* SSH Devices */}
        <Text style={[styles.secTitle, { color: theme.textDim }]}>
          SSH Servers ({devices.length})
        </Text>
        {devices.length === 0 ? (
          <View style={[styles.emptyCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
            <Text style={{ color: theme.textDim, fontSize: 13.5 }}>
              No SSH servers configured on your Aleph Desktop yet.
            </Text>
          </View>
        ) : (
          devices.map((dev) => {
            const devForwards = forwards.filter((f) => f.server_id === dev.id);
            const ok = dev.status.toLowerCase().includes('connected') || dev.status.toLowerCase() === 'ok';
            return (
              <View
                key={dev.id}
                style={[styles.deviceCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
              >
                <View style={styles.devHead}>
                  <HardDrives size={20} color={theme.tiles.devices} weight="fill" />
                  <View style={{ flex: 1 }}>
                    <Text style={[styles.devName, { color: theme.textMain }]}>{dev.name}</Text>
                    <Text style={[styles.devSub, { color: theme.textDim }]}>
                      {dev.username}@{dev.host}:{dev.port}
                    </Text>
                  </View>
                  <View style={[styles.statusBadge, { backgroundColor: ok ? theme.successSoft : theme.bgPanel }]}>
                    {ok ? (
                      <CheckCircle size={12} color={theme.success} weight="fill" />
                    ) : (
                      <WarningCircle size={12} color={theme.textDim} />
                    )}
                    <Text style={{ color: ok ? theme.success : theme.textDim, fontSize: 11, fontWeight: '700' }}>
                      {dev.status || 'saved'}
                    </Text>
                  </View>
                </View>

                {devForwards.length > 0 ? (
                  <Text style={{ color: theme.accent, fontSize: 12 }}>
                    Tunnels: {devForwards.map((f) => `:${f.bind_port} -> ${f.target_host}:${f.target_port}`).join(', ')}
                  </Text>
                ) : null}

                <View style={styles.devActions}>
                  <TouchableOpacity
                    onPress={() => void runTest(dev)}
                    disabled={testingId === dev.id}
                    style={[styles.actBtn, { backgroundColor: theme.bgPanel, borderColor: theme.borderSubtle }]}
                  >
                    {testingId === dev.id ? (
                      <ActivityIndicator size="small" color={theme.accent} />
                    ) : (
                      <Text style={[styles.actBtnText, { color: theme.textMain }]}>Test SSH</Text>
                    )}
                  </TouchableOpacity>

                  <TouchableOpacity
                    onPress={() => void openSftp(dev, '.')}
                    style={[styles.actBtn, { backgroundColor: theme.bgPanel, borderColor: theme.borderSubtle }]}
                  >
                    <Folder size={14} color={theme.accent} />
                    <Text style={[styles.actBtnText, { color: theme.textMain }]}>SFTP Files</Text>
                  </TouchableOpacity>

                  <TouchableOpacity
                    onPress={() => {
                      setSelectedDeviceId(dev.id);
                      clearActiveThread();
                      router.push('/(tabs)');
                    }}
                    style={[styles.actBtn, { backgroundColor: theme.accentFill, borderColor: theme.accentFill }]}
                  >
                    <ChatCircle size={14} color="#FFFFFF" />
                    <Text style={[styles.actBtnText, { color: '#FFFFFF' }]}>Run Task</Text>
                  </TouchableOpacity>
                </View>
              </View>
            );
          })
        )}

        {/* Active Listening Ports */}
        <Text style={[styles.secTitle, { color: theme.textDim, marginTop: 8 }]}>
          Desktop Listening Ports ({ports.length})
        </Text>
        <View style={[styles.groupCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
          {ports.length === 0 ? (
            <Text style={{ color: theme.textDim, padding: 14, fontSize: 13 }}>
              No local dev ports detected.
            </Text>
          ) : (
            ports.slice(0, 20).map((p, i) => (
              <View
                key={`${p.port}-${p.pid || i}`}
                style={[
                  styles.portRow,
                  i > 0 && { borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: theme.borderSubtle },
                ]}
              >
                <PlugsConnected size={16} color={theme.info} />
                <Text style={[styles.portNum, { color: theme.textMain }]}>:{p.port}</Text>
                <Text style={[styles.portProc, { color: theme.textDim }]} numberOfLines={1}>
                  {p.process_name || 'process'} {p.pid ? `(PID ${p.pid})` : ''}
                </Text>
              </View>
            ))
          )}
        </View>

        {/* Connected Databases */}
        <Text style={[styles.secTitle, { color: theme.textDim, marginTop: 8 }]}>
          Database Connections ({databases.length})
        </Text>
        <View style={[styles.groupCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
          {databases.length === 0 ? (
            <Text style={{ color: theme.textDim, padding: 14, fontSize: 13 }}>
              No database profiles saved on desktop.
            </Text>
          ) : (
            databases.map((db, i) => (
              <View
                key={db.id}
                style={[
                  styles.portRow,
                  i > 0 && { borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: theme.borderSubtle },
                ]}
              >
                <Database size={16} color={theme.tiles.memory} />
                <View style={{ flex: 1 }}>
                  <Text style={{ color: theme.textMain, fontSize: 14, fontWeight: '600' }}>
                    {db.name} ({db.kind})
                  </Text>
                  <Text style={{ color: theme.textDim, fontSize: 12 }} numberOfLines={1}>
                    {db.host ? `${db.host}:${db.port || ''}/${db.database || ''}` : db.path || 'local'}
                  </Text>
                </View>
                {db.readOnly ? (
                  <Text style={{ color: theme.success, fontSize: 11, fontWeight: '700' }}>RO</Text>
                ) : null}
              </View>
            ))
          )}
        </View>
      </ScrollView>

      {/* SFTP Browser Modal */}
      <Modal
        visible={Boolean(sftpServer)}
        transparent
        animationType="slide"
        onRequestClose={() => {
          setSftpServer(null);
          setPreviewFile(null);
        }}
      >
        <View style={[styles.modalRoot, { backgroundColor: theme.bgDeep, paddingTop: Math.max(14, insets.top + 6) }]}>
          <View style={styles.header}>
            <TouchableOpacity
              onPress={() => {
                if (previewFile) {
                  setPreviewFile(null);
                } else if (sftpPath !== '.') {
                  void openSftp(sftpServer!, parentPath(sftpPath));
                } else {
                  setSftpServer(null);
                }
              }}
              style={[styles.backBtn, { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle }]}
            >
              <ArrowLeft size={18} color={theme.textMain} />
            </TouchableOpacity>
            <Text style={[styles.title, { color: theme.textMain }]} numberOfLines={1}>
              {previewFile ? previewFile.path : `${sftpServer?.name || 'SFTP'} · ${sftpPath}`}
            </Text>
            <TouchableOpacity
              onPress={() => {
                setPreviewFile(null);
                setSftpServer(null);
              }}
              style={[styles.backBtn, { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle }]}
            >
              <X size={18} color={theme.textMain} />
            </TouchableOpacity>
          </View>

          {loadingSftp ? (
            <View style={styles.center}>
              <ActivityIndicator size="large" color={theme.accent} />
            </View>
          ) : previewFile ? (
            <ScrollView style={{ flex: 1 }} contentContainerStyle={{ padding: 16 }}>
              <Text style={[styles.codeText, { color: theme.textMain }]}>{previewFile.content}</Text>
            </ScrollView>
          ) : (
            <ScrollView contentContainerStyle={{ padding: 14, gap: 6 }}>
              {sftpEntries.map((entry) => (
                <TouchableOpacity
                  key={entry.path}
                  onPress={() =>
                    entry.is_dir ? void openSftp(sftpServer!, entry.path) : void readSftpFile(entry)
                  }
                  style={[styles.entryRow, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
                >
                  {entry.is_dir ? (
                    <Folder size={18} color={theme.tiles.projects} weight="fill" />
                  ) : (
                    <FileText size={18} color={theme.textMuted} />
                  )}
                  <Text style={{ flex: 1, color: theme.textMain, fontSize: 14 }} numberOfLines={1}>
                    {entry.name}
                  </Text>
                  <Text style={{ color: theme.textDim, fontSize: 11.5 }}>
                    {entry.is_dir ? '' : formatBytes(entry.size)}
                  </Text>
                  <CaretRight size={14} color={theme.textDim} />
                </TouchableOpacity>
              ))}
            </ScrollView>
          )}
        </View>
      </Modal>
    </View>
  );
}

const styles = StyleSheet.create({
  container: { flex: 1 },
  header: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    paddingHorizontal: 16,
    paddingBottom: 12,
    gap: 10,
  },
  backBtn: {
    width: 40,
    height: 40,
    borderRadius: 20,
    borderWidth: 1,
    alignItems: 'center',
    justifyContent: 'center',
  },
  title: {
    flex: 1,
    fontSize: 18,
    fontWeight: '700',
    textAlign: 'center',
  },
  scroll: {
    paddingHorizontal: 16,
    gap: 10,
  },
  secTitle: {
    fontSize: 12,
    fontWeight: '700',
    textTransform: 'uppercase',
    letterSpacing: 0.6,
    marginLeft: 2,
  },
  emptyCard: {
    borderWidth: 1,
    borderRadius: 16,
    padding: 16,
  },
  deviceCard: {
    borderWidth: 1,
    borderRadius: 18,
    padding: 14,
    gap: 10,
  },
  devHead: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 10,
  },
  devName: {
    fontSize: 15.5,
    fontWeight: '700',
  },
  devSub: {
    fontSize: 12,
    marginTop: 1,
  },
  statusBadge: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 4,
    borderRadius: 999,
    paddingHorizontal: 9,
    paddingVertical: 4,
  },
  devActions: {
    flexDirection: 'row',
    gap: 8,
  },
  actBtn: {
    flex: 1,
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'center',
    gap: 5,
    borderWidth: 1,
    borderRadius: 999,
    paddingVertical: 9,
  },
  actBtnText: {
    fontSize: 12.5,
    fontWeight: '700',
  },
  groupCard: {
    borderWidth: 1,
    borderRadius: 18,
    overflow: 'hidden',
  },
  portRow: {
    flexDirection: 'row',
    alignItems: 'center',
    paddingHorizontal: 14,
    paddingVertical: 12,
    gap: 10,
  },
  portNum: {
    fontSize: 14,
    fontWeight: '700',
    fontFamily: 'monospace',
    minWidth: 58,
  },
  portProc: {
    flex: 1,
    fontSize: 13,
  },
  modalRoot: {
    flex: 1,
  },
  center: {
    flex: 1,
    alignItems: 'center',
    justifyContent: 'center',
  },
  entryRow: {
    flexDirection: 'row',
    alignItems: 'center',
    borderWidth: 1,
    borderRadius: 13,
    paddingHorizontal: 13,
    paddingVertical: 11,
    gap: 10,
  },
  codeText: {
    fontSize: 12.5,
    lineHeight: 18,
    fontFamily: 'monospace',
  },
});
