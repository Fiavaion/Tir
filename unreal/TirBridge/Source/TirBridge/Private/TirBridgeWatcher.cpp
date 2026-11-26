// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#include "TirBridgeWatcher.h"

#include "HAL/FileManager.h"
#include "HAL/PlatformProcess.h"
#include "Landscape.h"
#include "Misc/DateTime.h"
#include "Misc/Paths.h"
#include "STirSetupWindow.h"
#include "TirBridgeSettings.h"
#include "TirLandscapeImporter.h"
#include "TirPython.h"

using namespace TirBridge;

FTirBridgeWatcher::~FTirBridgeWatcher()
{
	Stop();
}

void FTirBridgeWatcher::Start()
{
	if (TickHandle.IsValid())
	{
		return;
	}
	TickHandle = FTSTicker::GetCoreTicker().AddTicker(FTickerDelegate::CreateRaw(this, &FTirBridgeWatcher::Tick), 0.0f);
	if (!UsesPythonBridge())
	{
		WriteFlag(true);
		Note(FString::Printf(TEXT("watching %s"), *Root()));
	}
}

void FTirBridgeWatcher::Stop()
{
	if (TickHandle.IsValid())
	{
		FTSTicker::GetCoreTicker().RemoveTicker(TickHandle);
		TickHandle.Reset();
		DeleteFlag();
	}
}

bool FTirBridgeWatcher::IsWatching() const
{
	return TickHandle.IsValid() && !UsesPythonBridge();
}

bool FTirBridgeWatcher::UsesPythonBridge() const
{
	return GetDefault<UTirBridgeSettings>()->bUsePythonBridge;
}

void FTirBridgeWatcher::SetUsePythonBridge(bool bUsePython)
{
	UTirBridgeSettings* Settings = GetMutableDefault<UTirBridgeSettings>();
	if (Settings->bUsePythonBridge == bUsePython)
	{
		return;
	}
	Settings->bUsePythonBridge = bUsePython;
	Settings->SaveConfig();
	const FString Folder = ActiveLayerFolder();
	if (bUsePython)
	{
		WriteFlag(false);
		IFileManager::Get().MakeDirectory(*Folder, true);
		if (RunPython(FString::Printf(TEXT("import tir_plugin_glue; tir_plugin_glue.start_python_bridge(%s)"), *PyQuote(Folder))))
		{
			Note(FString::Printf(TEXT("handed %s to the Python bridge (tir_bridge.py)"), *Folder));
		}
		else
		{
			Note(FString::Printf(TEXT("the Python bridge did not start: tir_bridge.py must be in %s (push once from Tír) and the Python plugin on"),
				*Folder));
		}
	}
	else
	{
		RunPython(TEXT("import tir_plugin_glue; tir_plugin_glue.stop_python_bridge()"));
		// Pushes the Python bridge acked meanwhile are done: read the last ack again before acting on latest.json.
		States.Reset();
		WriteFlag(true);
		Note(FString::Printf(TEXT("the plugin is watching %s again"), *Root()));
	}
	Changed.Broadcast();
}

FString FTirBridgeWatcher::Root() const
{
	return ResolveBridgeRoot();
}

EBridgeRootSource FTirBridgeWatcher::RootSource() const
{
	EBridgeRootSource Source = EBridgeRootSource::Documents;
	ResolveBridgeRoot(&Source);
	return Source;
}

FString FTirBridgeWatcher::ActiveLayerFolder() const
{
	return LastLayerFolder.IsEmpty() ? FPaths::Combine(Root(), TEXT("Tir")) : LastLayerFolder;
}

void FTirBridgeWatcher::Note(const FString& Line)
{
	const FString Stamped = FDateTime::Now().ToString(TEXT("%H:%M:%S  ")) + Line;
	HistoryLines.Add(Stamped);
	if (HistoryLines.Num() > 200)
	{
		HistoryLines.RemoveAt(0, HistoryLines.Num() - 200);
	}
	UE_LOG(LogTirBridge, Log, TEXT("%s"), *Line);
	Changed.Broadcast();
}

void FTirBridgeWatcher::WriteFlag(bool bActive)
{
	const FString RootDir = Root();
	if (!IFileManager::Get().DirectoryExists(*RootDir))
	{
		return;
	}
	TSharedRef<FJsonObject> Flag = MakeShared<FJsonObject>();
	Flag->SetStringField(TEXT("plugin"), TEXT("TirBridge"));
	Flag->SetNumberField(TEXT("version"), ProtocolVersion);
	Flag->SetBoolField(TEXT("active"), bActive);
	Flag->SetNumberField(TEXT("pid"), FPlatformProcess::GetCurrentProcessId());
	Flag->SetNumberField(TEXT("time"), static_cast<double>(UnixNow()));
	WriteJsonAtomic(FPaths::Combine(RootDir, PluginFlagFile), Flag);
	LastFlag = FPlatformTime::Seconds();
}

void FTirBridgeWatcher::DeleteFlag()
{
	// Only a flag this editor wrote: another editor on the same folder keeps its own.
	const FString Path = FPaths::Combine(Root(), PluginFlagFile);
	bool bMissing = false;
	FString Error;
	if (const TSharedPtr<FJsonObject> Flag = ReadJsonObject(Path, bMissing, Error))
	{
		double Pid = 0;
		if (Flag->TryGetNumberField(TEXT("pid"), Pid) && static_cast<uint32>(Pid) == FPlatformProcess::GetCurrentProcessId())
		{
			IFileManager::Get().Delete(*Path, false, true, true);
		}
	}
}

TArray<FString> FTirBridgeWatcher::LayerFolders() const
{
	TArray<FString> Out;
	const FString RootDir = Root();
	auto IsLayer = [](const FString& Dir)
	{
		return IFileManager::Get().FileExists(*FPaths::Combine(Dir, TEXT("latest.json")))
			|| IFileManager::Get().FileExists(*FPaths::Combine(Dir, TEXT("pull.json")));
	};
	// The root itself, when the setting points at one layer folder.
	if (IsLayer(RootDir))
	{
		Out.Add(RootDir);
	}
	TArray<FString> Dirs;
	IFileManager::Get().FindFiles(Dirs, *FPaths::Combine(RootDir, TEXT("*")), false, true);
	Dirs.Sort();
	for (const FString& D : Dirs)
	{
		const FString Dir = FPaths::Combine(RootDir, D);
		if (IsLayer(Dir))
		{
			Out.Add(Dir);
		}
	}
	return Out;
}

bool FTirBridgeWatcher::Tick(float)
{
	const UTirBridgeSettings* Settings = GetDefault<UTirBridgeSettings>();
	const double Now = FPlatformTime::Seconds();
	if (bBusy || Settings->bUsePythonBridge || Now - LastPoll < FMath::Max(0.1f, Settings->PollSeconds))
	{
		return true;
	}
	LastPoll = Now;
	if (Now - LastFlag > 5.0)
	{
		WriteFlag(true);
	}
	PollAll();
	return true;
}

void FTirBridgeWatcher::PollAll()
{
	TGuardValue<bool> Busy(bBusy, true);
	for (const FString& Folder : LayerFolders())
	{
		ProcessPush(Folder, false, true);
		ProcessPull(Folder, false);
	}
}

/** The Python bridge's own wording for a failed check inside process_once: "exception: ValueError: ...". */
static FString ValueError(const FString& Message)
{
	return TEXT("exception: ValueError: ") + Message;
}

TSharedPtr<FJsonObject> FTirBridgeWatcher::ProcessPush(const FString& Folder, bool bForce, bool bAsk)
{
	FFolderState& State = States.FindOrAdd(Folder);
	const FString LatestPath = FPaths::Combine(Folder, TEXT("latest.json"));
	bool bMissing = false;
	FString Bad;
	const TSharedPtr<FJsonObject> Latest = ReadJsonObject(LatestPath, bMissing, Bad);
	if (!Latest.IsValid() || Latest->Values.IsEmpty())
	{
		if (!Bad.IsEmpty() && State.LoggedBad != Bad)
		{
			State.LoggedBad = Bad;
			UE_LOG(LogTirBridge, Warning, TEXT("bridge: unreadable: %s"), *Bad);
		}
		if (!Bad.IsEmpty() && State.AckedBad != Bad)
		{
			// Nothing to act on, but say why: Tír would otherwise wait for an ack that never comes.
			State.AckedBad = Bad;
			FAck Ack;
			Ack.Seq = MakeShared<FJsonValueNumber>(0);
			Ack.Message = FString::Printf(TEXT("latest.json could not be read (%s)"), *Bad);
			Ack.bWriteSplines = false;
			const TSharedRef<FJsonObject> Json = Ack.ToJson();
			WriteJsonAtomic(FPaths::Combine(Folder, TEXT("ack.json")), Json);
			Note(Ack.Message);
			return Json;
		}
		return nullptr;
	}
	State.AckedBad.Reset();
	State.LoggedBad.Reset();
	const TSharedPtr<FJsonValue> Seq = Latest->TryGetField(TEXT("seq"));
	if (!State.bSeqKnown)
	{
		FString Ignored;
		const TSharedPtr<FJsonObject> Done = ReadJsonObject(FPaths::Combine(Folder, TEXT("ack.json")), bMissing, Ignored);
		State.Seq = Done.IsValid() ? Done->TryGetField(TEXT("seq")) : nullptr;
		State.bSeqKnown = true;
	}
	if (!bForce && SameSeq(Seq, State.Seq))
	{
		return nullptr;
	}
	State.Seq = Seq;
	LastLayerFolder = Folder;

	FRunLog Log;
	FAck Ack;
	Ack.Seq = Seq;
	TWeakObjectPtr<ALandscape> PushedLand;
	TArray<FTirSetupAsk> Asks;
	auto Fail = [&](const FString& Message)
	{
		Ack.Message = Message;
		Log.Add(TEXT("bridge: ") + Message);
	};
	const TSharedPtr<FJsonValue> Version = Latest->TryGetField(TEXT("version"));
	const bool bVersionOk = !Version.IsValid()
		|| (Version->Type == EJson::Number && Version->AsNumber() == FMath::RoundToDouble(Version->AsNumber()) && Version->AsNumber() <= ProtocolVersion);
	const TSharedPtr<FJsonValue> LandscapeValue = Latest->TryGetField(TEXT("landscape"));
	FString SidecarRel;
	Latest->TryGetStringField(TEXT("sidecar"), SidecarRel);
	FString Sidecar, InsideError;
	if (!bVersionOk)
	{
		FString VersionText;
		Version->TryGetString(VersionText);
		Fail(ValueError(FString::Printf(TEXT("this push uses bridge protocol %s; the Tír Bridge plugin reads up to %d. "
			"Update the plugin (unreal/TirBridge in Tír's source) or use the Python bridge."),
			Version->Type == EJson::Number ? *SeqText(Version) : *VersionText, ProtocolVersion)));
	}
	else if (LandscapeValue.IsValid() && !LandscapeValue->IsNull() && LandscapeValue->Type != EJson::String)
	{
		Fail(ValueError(TEXT("latest.json: landscape must be text")));
	}
	else if (!ResolveInside(Folder, SidecarRel, Sidecar, InsideError))
	{
		Fail(ValueError(InsideError));
	}
	else
	{
		FImportOptions Options;
		Options.Sidecar = Sidecar;
		Options.LayerFolder = Folder;
		Latest->TryGetBoolField(TEXT("fit"), Options.bFit);
		if (LandscapeValue.IsValid() && LandscapeValue->Type == EJson::String)
		{
			Options.LandscapeName = LandscapeValue->AsString();
		}
		Options.bSaveAssets = GetDefault<UTirBridgeSettings>()->bSaveAssets;
		FString FoliageRel;
		if (Latest->TryGetStringField(TEXT("foliage"), FoliageRel) && !FoliageRel.IsEmpty())
		{
			FString FoliageError;
			if (!ResolveInside(Folder, FoliageRel, Options.FoliageManifest, FoliageError))
			{
				Options.FoliageManifest.Reset();
				Ack.Warnings.Add(TEXT("foliage was not placed: ") + FoliageError);
			}
		}
		Log.Add(FString::Printf(TEXT("bridge: push %s: %s (fit=%s, landscape=%s)"), *SeqText(Seq), *Sidecar,
			Options.bFit ? TEXT("True") : TEXT("False"), Options.LandscapeName.IsEmpty() ? TEXT("default") : *Options.LandscapeName));
		FImportResult Result = ImportPush(Options, Log);
		Ack.bOk = Result.bOk;
		Ack.Message = Result.Message;
		Ack.Warnings.Append(Result.Warnings);
		Ack.Layers = Result.Layers;
		Ack.PaintLayers = Result.PaintLayers;
		Ack.Splines = Result.Splines;
		Ack.Foliage = Result.Foliage;
		Ack.FoliageEmpty = Result.FoliageEmpty;
		Ack.Landscape = Result.Landscape;
		if (Ack.bOk)
		{
			// The same landscape the import used.
			TArray<FString> Ignored;
			FString Error;
			if (ALandscape* Land = SelectLandscape(Result.Landscape, Ignored, Error, Log))
			{
				RecordSizeInUnreal(Land, Result.SizeInUnreal);
				PushedLand = Land;
				Asks = PendingLayers(Land, Result.MaterialLayers, Result.FoliageEmpty, Result.FoliageKinds);
			}
			else
			{
				Ack.Warnings.Add(FString::Printf(TEXT("the size in Unreal (%s) was not recorded on the landscape, so a pull "
					"will come back at this size: %s"), *PyG(Result.SizeInUnreal), *Error));
			}
		}
	}
	const bool bWindow = !Asks.IsEmpty() && bAsk && STirSetupWindow::CanOpen();
	FString AskLine;
	if (!Asks.IsEmpty())
	{
		TArray<FString> Names;
		for (const FTirSetupAsk& A : Asks)
		{
			Names.Add(A.Describe());
		}
		AskLine = FString::Printf(TEXT("layers without a confirmed choice in the set-up: %s; %s"), *FString::Join(Names, TEXT(", ")),
			bWindow ? TEXT("opened the set-up window") : TEXT("the set-up window was not opened (unattended or script-driven run): choose them in the Tir tab"));
		Log.Add(AskLine);
	}
	Log.Flush(FPaths::Combine(Folder, TEXT("tir_import.log")));
	const TSharedRef<FJsonObject> Json = Ack.ToJson();
	WriteJsonAtomic(FPaths::Combine(Folder, TEXT("ack.json")), Json);
	LastStatus = FString::Printf(TEXT("push %s (%s): %s %s"), *SeqText(Seq), *FPaths::GetCleanFilename(Folder),
		Ack.bOk ? TEXT("ok,") : TEXT("FAILED,"), *Ack.Message);
	Note(LastStatus);
	for (const FString& W : Ack.Warnings)
	{
		Note(TEXT("  warning: ") + W);
	}
	if (!AskLine.IsEmpty())
	{
		Note(TEXT("  ") + AskLine);
	}
	if (bWindow)
	{
		STirSetupWindow::Open(PushedLand.Get(), Asks);
	}
	return Json;
}

TSharedPtr<FJsonObject> FTirBridgeWatcher::ProcessPull(const FString& Folder, bool bForce)
{
	bool bMissing = false;
	FString Error;
	const TSharedPtr<FJsonObject> Req = ReadJsonObject(FPaths::Combine(Folder, TEXT("pull.json")), bMissing, Error);
	if (!Req.IsValid() || Req->Values.IsEmpty())
	{
		return nullptr;
	}
	FString Ignored;
	const TSharedPtr<FJsonObject> Done = ReadJsonObject(FPaths::Combine(Folder, TEXT("pull-ack.json")), bMissing, Ignored);
	if (!bForce && Done.IsValid() && SameSeq(Done->TryGetField(TEXT("seq")), Req->TryGetField(TEXT("seq"))))
	{
		return nullptr;
	}
	FRunLog Log;
	Log.Add(FString::Printf(TEXT("bridge: pull %s"), *SeqText(Req->TryGetField(TEXT("seq")))));
	TSharedRef<FJsonObject> Ack = ExportLandscape(Folder, Req.ToSharedRef(), Log);
	Ack->SetNumberField(TEXT("time"), static_cast<double>(UnixNow()));
	WriteJsonAtomic(FPaths::Combine(Folder, TEXT("pull-ack.json")), Ack);
	Log.Add(FString::Printf(TEXT("bridge: pull ack %s ok=%s %s"), *SeqText(Ack->TryGetField(TEXT("seq"))),
		Ack->GetBoolField(TEXT("ok")) ? TEXT("True") : TEXT("False"), *Ack->GetStringField(TEXT("message"))));
	Log.Flush(FPaths::Combine(Folder, TEXT("tir_import.log")));
	Note(FString::Printf(TEXT("pull %s (%s): %s"), *SeqText(Ack->TryGetField(TEXT("seq"))), *FPaths::GetCleanFilename(Folder),
		*Ack->GetStringField(TEXT("message"))));
	const TArray<TSharedPtr<FJsonValue>>* Warnings = nullptr;
	if (Ack->TryGetArrayField(TEXT("warnings"), Warnings))
	{
		for (const TSharedPtr<FJsonValue>& W : *Warnings)
		{
			Note(TEXT("  warning: ") + W->AsString());
		}
	}
	return Ack;
}

TSharedPtr<FJsonObject> FTirBridgeWatcher::PullNow()
{
	const FString Folder = ActiveLayerFolder();
	IFileManager::Get().MakeDirectory(*Folder, true);
	// Answer the pull request Tír made last (same seq, so the watcher does not answer it again); without one, seq 0.
	bool bMissing = false;
	FString Error;
	if (IFileManager::Get().FileExists(*FPaths::Combine(Folder, TEXT("pull.json"))))
	{
		return ProcessPull(Folder, true);
	}
	TSharedRef<FJsonObject> Req = MakeShared<FJsonObject>();
	Req->SetNumberField(TEXT("seq"), 0);
	Req->SetNumberField(TEXT("res"), 1009);
	FRunLog Log;
	Log.Add(TEXT("bridge: pull now (no pull.json)"));
	TSharedRef<FJsonObject> Ack = ExportLandscape(Folder, Req, Log);
	Ack->SetNumberField(TEXT("time"), static_cast<double>(UnixNow()));
	WriteJsonAtomic(FPaths::Combine(Folder, TEXT("pull-ack.json")), Ack);
	Log.Flush(FPaths::Combine(Folder, TEXT("tir_import.log")));
	Note(FString::Printf(TEXT("pull now (%s): %s"), *FPaths::GetCleanFilename(Folder), *Ack->GetStringField(TEXT("message"))));
	return Ack;
}
