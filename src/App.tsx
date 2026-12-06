import { useCallback, useEffect, useRef, useState } from "react";
import "./App.css";
import { AppleID } from "./AppleID";
import { Device, DeviceInfo } from "./Device";
import { invoke } from "@tauri-apps/api/core";
import { open as openFileDialog, save as saveFileDialog } from "@tauri-apps/plugin-dialog";
import { useError } from "./ErrorContext";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  sideloadOperation,
  installSideStoreOperation,
  installLiveContainerOperation,
  Operation,
  OperationState,
  OperationUpdate,
} from "./components/operations";
import { listen } from "@tauri-apps/api/event";
import OperationView from "./components/OperationView";
import { toast } from "sonner";
import { Modal } from "./components/Modal";
import { Certificates } from "./pages/Certificates";
import { AppIds } from "./pages/AppIds";
import { Settings } from "./pages/Settings";
import { Pairing } from "./pages/Pairing";
import { getVersion } from "@tauri-apps/api/app";
import logo from "./logo.svg";
import { GlassCard } from "./components/GlassCard";
import { useTranslation } from "react-i18next";
import { usePlatform } from "./PlatformContext";

function App() {
  const { t } = useTranslation();

  const [operationState, setOperationState] = useState<OperationState | null>(
    null,
  );
  const [loggedInAs, setLoggedInAs] = useState<string | null>(null);
  const [selectedDevice, setSelectedDevice] = useState<DeviceInfo | null>(null);
  const [openModal, setOpenModal] = useState<
    null | "certificates" | "appids" | "pairing"
  >(null);
  const [version, setVersion] = useState<string>("");
  const [pendingIpa, setPendingIpa] = useState<{
    path: string;
    originalBundleId: string;
    originalName: string;
  } | null>(null);
  const [bundleIdInput, setBundleIdInput] = useState<string>("");
  const [nameInput, setNameInput] = useState<string>("");
  const [fileSharing, setFileSharing] = useState<boolean>(false);
  const [removePlugins, setRemovePlugins] = useState<boolean>(false);
  const [injectPaths, setInjectPaths] = useState<string[]>([]);
  const { err } = useError();

  const refreshDevicesRef = useRef<(() => void) | null>(null);

  const [noKeyringAvailable, setNoKeyringAvailable] = useState<boolean>(false);
  const { platform } = usePlatform();

  const checkKeyring = useCallback(async () => {
    try {
      let available = await invoke<boolean>("keyring_available");
      setNoKeyringAvailable(!available);
    } catch (e) {
      console.error("Unable to check keyring availability:", e);
      setNoKeyringAvailable(true);
    }
  }, []);

  useEffect(() => {
    checkKeyring();
  }, [checkKeyring]);

  useEffect(() => {
    const fetchVersion = async () => {
      const version = await getVersion();
      setVersion(version);
    };
    fetchVersion();
  }, []);

  const shortcutLabel = useCallback(
    (mac: string, windows: string, linux?: string) => {
      if (platform === "mac") return mac;
      if (platform === "linux") return linux ?? windows;
      return windows;
    },
    [platform],
  );

  const startOperation = useCallback(
    async (
      operation: Operation,
      params: { [key: string]: any },
    ): Promise<void> => {
      setOperationState({
        current: operation,
        started: [],
        failed: [],
        completed: [],
      });
      return new Promise<void>(async (resolve, reject) => {
        const unlistenFn = await listen<OperationUpdate>(
          "operation_" + operation.id,
          (event) => {
            setOperationState((old) => {
              if (old == null) return null;
              if (event.payload.updateType === "started") {
                return {
                  ...old,
                  started: [...old.started, event.payload.stepId],
                };
              } else if (event.payload.updateType === "finished") {
                return {
                  ...old,
                  completed: [...old.completed, event.payload.stepId],
                };
              } else if (event.payload.updateType === "failed") {
                return {
                  ...old,
                  failed: [
                    ...old.failed,
                    {
                      stepId: event.payload.stepId,
                      extraDetails: event.payload.extraDetails,
                    },
                  ],
                };
              }
              return old;
            });
          },
        );
        try {
          await invoke(operation.id + "_operation", params);
          unlistenFn();
          resolve();
        } catch (e) {
          unlistenFn();
          reject(e);
        }
      });
    },
    [setOperationState],
  );

  const ensuredLoggedIn = useCallback((): boolean => {
    if (loggedInAs) return true;
    toast.error(t("app.must_be_logged_in"));
    return false;
  }, [loggedInAs, t]);

  const ensureSelectedDevice = useCallback((): boolean => {
    if (selectedDevice) return true;
    toast.error(t("app.must_select_device"));
    return false;
  }, [selectedDevice, t]);

  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if (event.key === undefined) return;
      const key = event.key.toLowerCase();
      const primaryPressed = platform === "mac" ? event.metaKey : event.ctrlKey;
      if (!primaryPressed) return;

      if (!event.shiftKey && key === "p") {
        event.preventDefault();
        if (!ensureSelectedDevice()) return;
        setOpenModal("pairing");
      } else if (event.shiftKey && key === "c") {
        event.preventDefault();
        if (!ensuredLoggedIn()) return;
        setOpenModal("certificates");
      } else if (event.shiftKey && key === "a") {
        event.preventDefault();
        if (!ensuredLoggedIn()) return;
        setOpenModal("appids");
      } else if (!event.shiftKey && key === "r") {
        event.preventDefault();
        refreshDevicesRef.current?.();
      }
    };

    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, [platform, ensureSelectedDevice, ensuredLoggedIn]);

  // Choose an IPA and open the options window. `forInstall` = the user wants to
  // install it right away (needs sign-in + device); otherwise it is only edited/exported.
  const pickIpa = async (forInstall: boolean) => {
    if (forInstall && (!ensuredLoggedIn() || !ensureSelectedDevice())) return;
    const path = await openFileDialog({
      multiple: false,
      filters: [{ name: t("app.ipa_files"), extensions: ["ipa"] }],
    });
    if (!path) return;
    try {
      const info = await invoke<{ bundleId: string; name: string }>(
        "read_ipa_info",
        { appPath: path as string },
      );
      setBundleIdInput(info.bundleId);
      setNameInput(info.name);
      setFileSharing(false);
      setRemovePlugins(false);
      setInjectPaths([]);
      setPendingIpa({
        path: path as string,
        originalBundleId: info.bundleId,
        originalName: info.name,
      });
    } catch (e) {
      console.error(e);
      if (forInstall) {
        // Could not read the IPA: install it unchanged.
        startOperation(sideloadOperation, { appPath: path as string }).catch(
          (e) => console.error(e.message),
        );
      } else {
        toast.error(err(t("app.ipa_read_failed"), e as any));
      }
    }
  };

  const buildIpaOptions = useCallback(() => {
    if (!pendingIpa) return null;
    const newId = bundleIdInput.trim();
    if (!/^[A-Za-z0-9.-]+$/.test(newId) || /^\.|\.$|\.\./.test(newId)) {
      toast.warning(t("app.bundle_id_invalid"));
      return null;
    }
    const newName = nameInput.trim();
    return {
      bundleId: newId !== pendingIpa.originalBundleId ? newId : null,
      appName:
        newName && newName !== pendingIpa.originalName ? newName : null,
      fileSharing,
      removePlugins,
      inject: injectPaths,
    };
  }, [
    pendingIpa,
    bundleIdInput,
    nameInput,
    fileSharing,
    removePlugins,
    injectPaths,
    t,
  ]);

  return (
    <main className="workspace">
      <header className="workspace-header">
        <div className="header-left">
          <div className="title-block">
            <img src={logo} alt={t("app.logo_alt")} className="logo" />
            <div>
              <h1 className="title">IPAForge</h1>
              <p className="subtitle">{t("subtitle")}</p>
            </div>
          </div>
          <span className="version-pill">
            {t("version")} {version}
          </span>
        </div>
        <div className="header-actions">
          <button
            className="toolbar-button"
            onClick={async () => {
              try {
                await openUrl("https://github.com/nab138/iloader");
              } catch (error) {
                console.error("Failed to open link", error);
                toast.error(t("app.open_github_failed"));
              }
            }}
          >
            {t("app.based_on")}
          </button>
          <button
            className="toolbar-button"
            onClick={async () => {
              try {
                await openUrl("https://github.com/Y4ll/Iloader-ipa");
              } catch (error) {
                console.error("Failed to open link", error);
                toast.error(t("app.open_github_failed"));
              }
            }}
          >
            {t("app.github")}
          </button>
        </div>
      </header>
      <div className="workspace-body">
        <aside className="workspace-sidebar">
          <section className="workspace-section">
            <div className="section-header">
              <p className="section-label">{t("app.section_account")}</p>
              {/* here to ensure spacing and stuff is correct */}
              <span className="section-hint placeholder" aria-hidden="true">
                Placeholder
              </span>
            </div>
            <GlassCard className="panel">
              <AppleID
                loggedInAs={loggedInAs}
                setLoggedInAs={setLoggedInAs}
                noKeyringAvailable={noKeyringAvailable}
              />
            </GlassCard>
          </section>
          <section className="workspace-section">
            <p className="section-label">{t("app.section_management")}</p>
            <div className="workspace-list">
              <button
                className="workspace-list-item"
                onClick={() => {
                  if (!ensureSelectedDevice()) return;
                  setOpenModal("pairing");
                }}
              >
                {t("app.manage_pairing_file")}{" "}
                <span aria-hidden="true">{shortcutLabel("⌘P", "Ctrl+P")}</span>
              </button>
              <button
                className="workspace-list-item"
                onClick={() => {
                  refreshDevicesRef.current?.();
                }}
              >
                {t("app.refresh_devices")}{" "}
                <span aria-hidden="true">{shortcutLabel("⌘R", "Ctrl+R")}</span>
              </button>
              <button
                className="workspace-list-item"
                onClick={() => {
                  if (!ensuredLoggedIn()) return;
                  setOpenModal("certificates");
                }}
              >
                {t("app.certificates")}{" "}
                <span aria-hidden="true">
                  {shortcutLabel("⌘⇧C", "Ctrl+Shift+C")}
                </span>
              </button>
              <button
                className="workspace-list-item"
                onClick={() => {
                  if (!ensuredLoggedIn()) return;
                  setOpenModal("appids");
                }}
              >
                {t("app.app_ids")}{" "}
                <span aria-hidden="true">
                  {shortcutLabel("⌘⇧A", "Ctrl+Shift+A")}
                </span>
              </button>
            </div>
          </section>
        </aside>
        <section className="workspace-content">
          <section className="workspace-section">
            <div className="section-header">
              <p className="section-label">{t("app.devices")}</p>
              <span className="section-hint">
                {selectedDevice
                  ? t("app.active_device", {
                      name: `${selectedDevice.name} (${selectedDevice.version})`,
                    })
                  : t("app.select_device")}
              </span>
            </div>
            <GlassCard className="panel">
              <Device
                selectedDevice={selectedDevice}
                setSelectedDevice={setSelectedDevice}
                registerRefresh={(fn) => {
                  refreshDevicesRef.current = fn ?? null;
                }}
              />
            </GlassCard>
          </section>
          <section className="workspace-section">
            <div className="section-header">
              <p className="section-label">{t("app.installers")}</p>
              <span className="section-hint">{t("app.choose_build")}</span>
            </div>
            <GlassCard className="panel">
              <div className="action-row single-row">
                <button
                  onClick={() => {
                    if (!ensuredLoggedIn() || !ensureSelectedDevice()) return;
                    startOperation(installSideStoreOperation, {
                      nightly: false,
                      liveContainer: false,
                    }).catch((e) => {
                      console.log(e.type);
                      console.error(e.message);
                    });
                  }}
                >
                  {t("app.sidestore_stable")}
                </button>
                <button
                  onClick={() => {
                    if (!ensuredLoggedIn() || !ensureSelectedDevice()) return;
                    startOperation(installSideStoreOperation, {
                      nightly: true,
                      liveContainer: false,
                    }).catch((e) => {
                      console.log(e.type);
                      console.error(e.message);
                    });
                  }}
                >
                  {t("app.sidestore_nightly")}
                </button>
                <button
                  onClick={() => {
                    if (!ensuredLoggedIn() || !ensureSelectedDevice()) return;
                    startOperation(installLiveContainerOperation, {
                      nightly: false,
                      liveContainer: true,
                    }).catch((e) => {
                      console.log(e.type);
                      console.error(e.message);
                    });
                  }}
                >
                  {t("app.livecontainer_sidestore_stable")}
                </button>
                <button
                  onClick={() => {
                    if (!ensuredLoggedIn() || !ensureSelectedDevice()) return;
                    startOperation(installLiveContainerOperation, {
                      nightly: true,
                      liveContainer: true,
                    }).catch((e) => {
                      console.log(e.type);
                      console.error(e.message);
                    });
                  }}
                >
                  {t("app.livecontainer_sidestore_nightly")}
                </button>
                <button
                  onClick={() => pickIpa(true)}
                >
                  {t("app.import_ipa")}
                </button>
              </div>
            </GlassCard>
          </section>
          <section className="workspace-section">
            <div className="section-header">
              <p className="section-label">
                {t("app.ipa_tools")} <span className="new-badge">{t("app.new")}</span>
              </p>
              <span className="section-hint">{t("app.ipa_tools_hint")}</span>
            </div>
            <GlassCard className="panel">
              <p className="ipa-tools-desc">{t("app.ipa_tools_desc")}</p>
              <div className="ipa-chips">
                {[
                  t("app.chip_bundle"),
                  t("app.chip_name"),
                  t("app.chip_tweaks"),
                  t("app.chip_files"),
                  t("app.chip_plugins"),
                  t("app.chip_export"),
                ].map((c) => (
                  <span key={c} className="ipa-chip">
                    {c}
                  </span>
                ))}
              </div>
              <div className="action-row single-row">
                <button onClick={() => pickIpa(false)}>{t("app.edit_ipa")}</button>
              </div>
            </GlassCard>
          </section>
          <section className="workspace-section">
            <p className="section-label">{t("app.settings")}</p>
            <GlassCard className="panel settings-panel">
              <Settings
                ensureSelectedDevice={ensureSelectedDevice}
                setSelectedDevice={setSelectedDevice}
                platform={platform}
                shortcutLabel={shortcutLabel}
                checkKeyring={checkKeyring}
              />
            </GlassCard>
          </section>
          {operationState && (
            <OperationView
              operationState={operationState}
              closeMenu={() => setOperationState(null)}
            />
          )}
        </section>
      </div>
      <Modal
        sizeFit
        isOpen={pendingIpa !== null}
        close={() => setPendingIpa(null)}
      >
        <h2>{t("app.ipa_options_title")}</h2>
        <p>{t("app.ipa_options_desc")}</p>
        <form
          className="ipa-options"
          onSubmit={(e) => {
            e.preventDefault();
            const options = buildIpaOptions();
            if (!options || !pendingIpa) return;
            if (!ensuredLoggedIn() || !ensureSelectedDevice()) return;
            const path = pendingIpa.path;
            setPendingIpa(null);
            startOperation(sideloadOperation, {
              appPath: path,
              options,
            }).catch((e) => {
              console.log(e.type);
              console.error(e.message);
            });
          }}
        >
          <label className="ipa-field">
            {t("app.bundle_id_title")}
            <input
              type="text"
              autoFocus
              spellCheck={false}
              autoCapitalize="off"
              placeholder="com.example.app"
              value={bundleIdInput}
              onChange={(e) => setBundleIdInput(e.target.value)}
            />
          </label>
          {pendingIpa &&
            bundleIdInput.trim() !== pendingIpa.originalBundleId && (
              <p className="settings-hint">
                {t("app.bundle_id_original", {
                  id: pendingIpa.originalBundleId,
                })}
              </p>
            )}
          <label className="ipa-field">
            {t("app.app_name")}
            <input
              type="text"
              value={nameInput}
              onChange={(e) => setNameInput(e.target.value)}
            />
          </label>
          <label className="ipa-check">
            <input
              type="checkbox"
              checked={fileSharing}
              onChange={(e) => setFileSharing(e.target.checked)}
            />
            {t("app.file_sharing")}
          </label>
          <label className="ipa-check">
            <input
              type="checkbox"
              checked={removePlugins}
              onChange={(e) => setRemovePlugins(e.target.checked)}
            />
            {t("app.remove_plugins")}
          </label>
          <div className="ipa-tweaks">
            <span>{t("app.tweaks")}</span>
            {injectPaths.map((p) => (
              <div key={p} className="ipa-tweak">
                <span className="ipa-tweak-name">
                  {p.split(/[\\/]/).pop()}
                </span>
                <button
                  type="button"
                  className="action-button"
                  onClick={() =>
                    setInjectPaths((prev) => prev.filter((x) => x !== p))
                  }
                >
                  ✕
                </button>
              </div>
            ))}
            <div className="certs-buttons">
              <button
                type="button"
                className="action-button"
                onClick={async () => {
                  const picked = await openFileDialog({
                    multiple: true,
                    filters: [{ name: "dylib", extensions: ["dylib"] }],
                  });
                  if (!picked) return;
                  const list = Array.isArray(picked) ? picked : [picked];
                  setInjectPaths((prev) => [
                    ...prev,
                    ...list.filter((x) => !prev.includes(x)),
                  ]);
                }}
              >
                {t("app.add_dylib")}
              </button>
              <button
                type="button"
                className="action-button"
                onClick={async () => {
                  const picked = await openFileDialog({
                    directory: true,
                    multiple: false,
                  });
                  if (!picked || Array.isArray(picked)) return;
                  if (!picked.endsWith(".framework")) {
                    toast.warning(t("app.framework_invalid"));
                    return;
                  }
                  setInjectPaths((prev) =>
                    prev.includes(picked) ? prev : [...prev, picked],
                  );
                }}
              >
                {t("app.add_framework")}
              </button>
            </div>
            {injectPaths.length > 0 && (
              <p className="settings-hint">{t("app.tweaks_hint")}</p>
            )}
          </div>
          <div className="certs-buttons">
            <button type="submit" className="action-button primary">
              {t("app.bundle_id_install")}
            </button>
            <button
              type="button"
              className="action-button"
              onClick={async () => {
                const options = buildIpaOptions();
                if (!options || !pendingIpa) return;
                const dest = await saveFileDialog({
                  defaultPath: `${nameInput.trim() || pendingIpa.originalName}.ipa`,
                  filters: [{ name: t("app.ipa_files"), extensions: ["ipa"] }],
                });
                if (!dest) return;
                toast.promise(
                  invoke("export_ipa", {
                    appPath: pendingIpa.path,
                    destPath: dest,
                    options,
                  }),
                  {
                    loading: t("app.exporting"),
                    success: t("app.export_success"),
                    error: (e) => err(t("app.export_failed"), e),
                  },
                );
              }}
            >
              {t("app.export_ipa")}
            </button>
            <button
              type="button"
              className="action-button"
              onClick={() => {
                if (!pendingIpa) return;
                setBundleIdInput(pendingIpa.originalBundleId);
                setNameInput(pendingIpa.originalName);
                setFileSharing(false);
                setRemovePlugins(false);
                setInjectPaths([]);
              }}
            >
              {t("app.bundle_id_reset")}
            </button>
          </div>
        </form>
      </Modal>
      <Modal
        isOpen={openModal === "certificates"}
        close={() => setOpenModal(null)}
      >
        <Certificates />
      </Modal>
      <Modal isOpen={openModal === "appids"} close={() => setOpenModal(null)}>
        <AppIds />
      </Modal>
      <Modal isOpen={openModal === "pairing"} close={() => setOpenModal(null)}>
        <Pairing />
      </Modal>
    </main>
  );
}

export default App;
