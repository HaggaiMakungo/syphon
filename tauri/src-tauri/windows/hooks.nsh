!define SYPHON_EXTENSION_ID "laaoobnmccepjhohelgolfeknepaeieb"
!define SYPHON_ALLOWED_ORIGINS '"chrome-extension://laaoobnmccepjhohelgolfeknepaeieb/"'

; Writes UTF-8 (no BOM) text from $1 to file path $2.
!macro SYPHON_WRITE_UTF8
  System::Call 'kernel32::WideCharToMultiByte(i 65001, i 0, w r1, i -1, p 0, i 0, p 0, p 0) i .r3'
  ${If} $3 > 1
    System::Alloc $3
    Pop $4
    IntOp $3 $3 - 1
    System::Call 'kernel32::WideCharToMultiByte(i 65001, i 0, w r1, i -1, p r4, i r3, p 0, p 0)'
    System::Call 'kernel32::CreateFileW(w r2, i 0x40000000, i 0, p 0, i 2, i 0x80, p 0) p .r5'
    ${If} $5 != "-1"
      System::Call 'kernel32::WriteFile(p r5, p r4, i r3, *i .r6, p 0)'
      System::Call 'kernel32::CloseHandle(p r5)'
    ${EndIf}
    System::Free $4
  ${EndIf}
!macroend

!macro SYPHON_CHECK_RUNNING IMAGE
  nsExec::ExecToStack '"$SYSDIR\tasklist.exe" /FI "IMAGENAME eq ${IMAGE}" /NH /FO CSV'
  Pop $0
  Pop $1
  ${WordReplace} "$1" "${IMAGE}" "" "+" $2
  ${If} $1 != $2
    ${IfNot} ${Silent}
      MessageBox MB_OK|MB_ICONEXCLAMATION "Syphon (${IMAGE}) is currently running. Please close Syphon and any active transfers, then run setup again."
    ${EndIf}
    Abort
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro SYPHON_CHECK_RUNNING "Syphon.exe"
  !insertmacro SYPHON_CHECK_RUNNING "syphon-host.exe"
  !insertmacro SYPHON_CHECK_RUNNING "Syphon.NativeHost.exe"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  CreateDirectory "$INSTDIR\host"
  ${WordReplace} "$INSTDIR" "\" "\\" "+" $0

  StrCpy $1 '{"desktopPath":"$0\\${MAINBINARYNAME}.exe","allowedOrigins":[${SYPHON_ALLOWED_ORIGINS}]}'
  StrCpy $2 "$INSTDIR\host\host-settings.json"
  !insertmacro SYPHON_WRITE_UTF8

  StrCpy $1 '{"name":"com.syphon.downloads","description":"Syphon browser connection","path":"$0\\host\\syphon-host.exe","type":"stdio","allowed_origins":[${SYPHON_ALLOWED_ORIGINS}]}'
  StrCpy $2 "$INSTDIR\host\com.syphon.downloads.json"
  !insertmacro SYPHON_WRITE_UTF8

  ; Syphon Setup asks about the browser connection on its own screen, so it has this step left out.
  ${GetOptions} $CMDLINE "/SKIPBROWSER" $0
  ${If} ${Errors}
    WriteRegStr SHCTX "Software\Google\Chrome\NativeMessagingHosts\com.syphon.downloads" "" "$INSTDIR\host\com.syphon.downloads.json"
    WriteRegStr SHCTX "Software\Microsoft\Edge\NativeMessagingHosts\com.syphon.downloads" "" "$INSTDIR\host\com.syphon.downloads.json"
  ${EndIf}

  ; Windows' own Uninstall button opens Syphon Setup's removal screen.
  WriteRegStr SHCTX "${UNINSTKEY}" "UninstallString" '"$INSTDIR\setup\Syphon Setup.exe" --uninstall'
  WriteRegStr SHCTX "${UNINSTKEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S /$MultiUser.InstallMode'

  CreateShortCut "$SMPROGRAMS\Syphon.lnk" "$INSTDIR\${MAINBINARYNAME}.exe" "--open" "$INSTDIR\${MAINBINARYNAME}.exe" 0
  ${If} ${Silent}
  ${AndIf} $NoShortcutMode <> 1
    CreateShortCut "$DESKTOP\Syphon.lnk" "$INSTDIR\${MAINBINARYNAME}.exe" "--open" "$INSTDIR\${MAINBINARYNAME}.exe" 0
  ${EndIf}

  IfSilent _syphon_skip_legacy_prompt
  IfFileExists "$PROGRAMFILES64\Syphon\Uninstall.exe" 0 _syphon_skip_legacy_prompt
  MessageBox MB_YESNO|MB_ICONQUESTION "An older version of Syphon is installed in Program Files. Your downloads and settings are preserved.$\r$\n$\r$\nWould you like to uninstall the old version now?" IDNO _syphon_skip_legacy_prompt
  Exec '"$PROGRAMFILES64\Syphon\Uninstall.exe" --uninstall'
_syphon_skip_legacy_prompt:
!macroend

!macro SYPHON_FORGET_BROWSER ROOT KEY
  ReadRegStr $0 ${ROOT} "Software\${KEY}\NativeMessagingHosts\com.syphon.downloads" ""
  ${If} $0 == "$INSTDIR\host\com.syphon.downloads.json"
    DeleteRegKey ${ROOT} "Software\${KEY}\NativeMessagingHosts\com.syphon.downloads"
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; A copy for all users can also have a record of this user's own.
  !insertmacro SYPHON_FORGET_BROWSER HKCU "Google\Chrome"
  !insertmacro SYPHON_FORGET_BROWSER HKCU "Microsoft\Edge"
  !insertmacro SYPHON_FORGET_BROWSER SHCTX "Google\Chrome"
  !insertmacro SYPHON_FORGET_BROWSER SHCTX "Microsoft\Edge"
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Syphon"
  StrCmp $0 '"$INSTDIR\${MAINBINARYNAME}.exe" --startup' 0 _syphon_keep_run
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Syphon"
_syphon_keep_run:

  Delete "$INSTDIR\host\host-settings.json"
  Delete "$INSTDIR\host\com.syphon.downloads.json"
  Delete "$SMPROGRAMS\Syphon.lnk"
  RMDir "$INSTDIR\host"
  RMDir "$INSTDIR"
!macroend
