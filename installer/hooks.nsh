; Deck Studio: hooks into Tauri's NSIS installer (crates/studio/tauri.conf.json -> installerHooks).
;
; The wizard starts with a language dialog (German / English, displayLanguageSelector); that choice is also the
; app's language. Once it is stored, updates and reinstalls skip the dialog and keep it.
; deckd.exe (the backend) runs all the time, so it must stop before its files are replaced or removed.
; After installing it is registered for autostart (HKCU Run, per user like the install) and started, unless
; autostart was switched off in the app: that choice (value "Autostart" = 0, crates/deckd/src/autostart.rs) survives
; updates and reinstalls.
; Data (%LOCALAPPDATA%\DeckStudio) is only removed if the user ticks "delete app data" on uninstall,
; never during an update.

!define DECK_RUNKEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define DECK_DATA "$LOCALAPPDATA\DeckStudio"

!macro DECK_STOP_BACKEND
  ${If} ${FileExists} "$INSTDIR\deckd.exe"
    ; ends supervisor and worker cleanly (flushes the config), waits up to 5 s
    nsExec::Exec '"$INSTDIR\deckd.exe" --shutdown'
    Pop $0
  ${EndIf}
  ; whatever is left (hung, or started from another folder); taskkill only reaches this user's processes
  nsExec::Exec 'taskkill /F /T /IM deckd.exe'
  Pop $0
  Sleep 500
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro DECK_STOP_BACKEND
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; Language of the app: the one picked in the wizard's language dialog (or remembered from the last install).
  ; deckd and the app window read it from here; changing it in the app writes it back (crates/deckd/src/lang.rs),
  ; so the next installer run uses it too. MUI would only save it at the end, after deckd has started.
  WriteRegStr HKCU "${MANUPRODUCTKEY}" "Installer Language" $LANGUAGE
  ClearErrors
  ReadRegDWORD $0 HKCU "${MANUPRODUCTKEY}" "Autostart"
  ${If} ${Errors}
  ${OrIf} $0 <> 0
    WriteRegStr HKCU "${DECK_RUNKEY}" "DeckStudio" '"$INSTDIR\deckd.exe"'
  ${EndIf}
  ; start the backend now (not elevated: currentUser install). DeckStudio.exe would start it too.
  Exec '"$INSTDIR\deckd.exe"'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro DECK_STOP_BACKEND
  ${If} $UpdateMode <> 1
    DeleteRegValue HKCU "${DECK_RUNKEY}" "DeckStudio"
    DeleteRegValue HKCU "${MANUPRODUCTKEY}" "Autostart"
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    RMDir /r "${DECK_DATA}"
  ${EndIf}
!macroend
