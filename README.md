# IPAForge

Instala SideStore (u otras apps) en tu iPhone/iPad e importa tu archivo de pairing desde el escritorio. Modifica el IPA antes de instalarlo: bundle ID, nombre, tweaks y más.

> **IPAForge no es la app oficial de iloader.** Es una versión modificada (fork) de [iloader](https://github.com/nab138/iloader) de nab138, mantenida de forma independiente. No está afiliada ni respaldada por el autor original. Proyecto y sitio originales: [github.com/nab138/iloader](https://github.com/nab138/iloader) · [iloader.app](https://iloader.app).

## Qué agrega esta versión

- **Opciones del IPA antes de instalar**: cambiar el bundle ID, el nombre de la app, activar compartir archivos, quitar extensiones (PlugIns).
- **Inyección de tweaks**: `.dylib` y carpetas `.framework`.
- **Exportar el IPA modificado** sin instalarlo.
- **Selector de team** cuando la cuenta tiene varios.
- **Descargas en streaming** con cache (ETag) y reintentos.
- **Ocultar información sensible** (correos, IDs de dispositivo) en los logs.
- Correcciones: esperas de 2FA que no bloquean, la sesión sigue visible durante una instalación, la selección de dispositivo se mantiene al refrescar, entre otras.

Se mantienen las funciones de iloader: instalar SideStore / LiveContainer + SideStore, importar cualquier IPA, gestionar archivos de pairing, ver y revocar certificados y App IDs, y sugerencias para errores comunes.

## Cómo usar

1. Instala usbmuxd para tu plataforma:
   - Windows: [iTunes](https://apple.co/ms)
   - macOS: incluido
   - Linux: normalmente incluido; si no, instálalo con tu gestor de paquetes
2. Descarga el instalador desde la sección **Releases** (o desde los artefactos de **Actions**).
3. Conecta tu dispositivo y abre la app.
4. Inicia sesión con tu Apple ID.
5. Elige la acción (por ejemplo, instalar SideStore o importar un IPA).

## Solución de problemas

- Copia el mensaje de error completo y abre un [issue](https://github.com/Y4ll/Iloader-ipa/issues).
- Usa "Ver logs" en Ajustes. Si no aparece nada, cambia el nivel a "Debug".
- Los logs con más detalle están en:
  - Windows: `%APPDATA%\com.y4ll.ipaforge\logs`
  - macOS: `~/Library/Application Support/com.y4ll.ipaforge/logs`
  - Linux: `~/.local/share/com.y4ll.ipaforge/logs/`

## Compilar

Requisitos: [Node.js](https://nodejs.org) o [Bun](https://bun.sh), [Rust](https://rustup.rs) y las [dependencias de Tauri 2](https://tauri.app/start/prerequisites/).

```bash
bun install        # o: npm install
bun run tauri dev  # desarrollo
bun run tauri build
```

Cada push ejecuta el workflow de GitHub Actions que compila para Windows, macOS y Linux.

## Traducciones

Los textos están en `src/locales/*.json` (31 idiomas). Los idiomas sin una clave nueva usan inglés por defecto. Los pull requests son bienvenidos.

## Créditos y licencia

- Basado en [iloader](https://github.com/nab138/iloader) de **nab138** (licencia MIT). La firma y autenticación usan [isideload](https://github.com/nab138/isideload).
- El código se distribuye bajo la licencia MIT (ver `LICENSE`). Se conserva el aviso de marca original en `LICENSE-BRANDING`: el nombre "iloader" y su logo pertenecen a su autor y no se usan aquí. El logo de IPAForge es propio.
