!macro NSIS_HOOK_POSTINSTALL
  ; Register Windows AutoPlay ("导入照片 · Lumen") for camera SD cards and removable media.
  ; Uses SHCTX so currentUser installs write cleanly under HKCU without requiring UAC.
  WriteRegStr SHCTX "Software\Classes\Lumen.ImportDrive" "" "${PRODUCTNAME} Photo Import"
  WriteRegStr SHCTX "Software\Classes\Lumen.ImportDrive\DefaultIcon" "" "$INSTDIR\${MAINBINARYNAME}.exe,0"
  WriteRegStr SHCTX "Software\Classes\Lumen.ImportDrive\shell\import" "" "导入照片"
  WriteRegStr SHCTX "Software\Classes\Lumen.ImportDrive\shell\import\command" "" "$"$INSTDIR\${MAINBINARYNAME}.exe$" --import $"%L$""

  WriteRegStr SHCTX "Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers\Handlers\LumenImportAutoPlayHandler" "Action" "导入照片"
  WriteRegStr SHCTX "Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers\Handlers\LumenImportAutoPlayHandler" "Provider" "${PRODUCTNAME}"
  WriteRegStr SHCTX "Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers\Handlers\LumenImportAutoPlayHandler" "DefaultIcon" "$INSTDIR\${MAINBINARYNAME}.exe,0"
  WriteRegStr SHCTX "Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers\Handlers\LumenImportAutoPlayHandler" "InvokeProgID" "Lumen.ImportDrive"
  WriteRegStr SHCTX "Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers\Handlers\LumenImportAutoPlayHandler" "InvokeVerb" "import"

  WriteRegStr SHCTX "Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers\EventHandlers\ShowPicturesOnArrival" "LumenImportAutoPlayHandler" ""
  WriteRegStr SHCTX "Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers\EventHandlers\MixedContentOnArrival" "LumenImportAutoPlayHandler" ""
  WriteRegStr SHCTX "Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers\EventHandlers\PlayVideoFilesOnArrival" "LumenImportAutoPlayHandler" ""
  WriteRegStr SHCTX "Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers\EventHandlers\UnknownContentOnArrival" "LumenImportAutoPlayHandler" ""
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegValue SHCTX "Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers\EventHandlers\ShowPicturesOnArrival" "LumenImportAutoPlayHandler"
  DeleteRegValue SHCTX "Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers\EventHandlers\MixedContentOnArrival" "LumenImportAutoPlayHandler"
  DeleteRegValue SHCTX "Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers\EventHandlers\PlayVideoFilesOnArrival" "LumenImportAutoPlayHandler"
  DeleteRegValue SHCTX "Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers\EventHandlers\UnknownContentOnArrival" "LumenImportAutoPlayHandler"
  DeleteRegKey SHCTX "Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers\Handlers\LumenImportAutoPlayHandler"
  DeleteRegKey SHCTX "Software\Classes\Lumen.ImportDrive"
!macroend
