// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#include "TirPython.h"

#include "HAL/FileManager.h"
#include "IPythonScriptPlugin.h"
#include "Misc/Paths.h"
#include "TirBridgeProtocol.h"

namespace TirBridge
{
	bool PythonReady()
	{
		const IPythonScriptPlugin* Python = IPythonScriptPlugin::Get();
		return Python && Python->IsPythonAvailable() && Python->IsPythonInitialized();
	}

	FString PyQuote(const FString& Text)
	{
		FString Out = TEXT("\"");
		for (TCHAR C : Text)
		{
			switch (C)
			{
			case '\\': Out += TEXT("\\\\"); break;
			case '"': Out += TEXT("\\\""); break;
			case '\n': Out += TEXT("\\n"); break;
			case '\r': Out += TEXT("\\r"); break;
			case '\t': Out += TEXT("\\t"); break;
			default:
				if (C < 0x20)
				{
					Out += FString::Printf(TEXT("\\x%02x"), static_cast<uint32>(C));
				}
				else
				{
					Out.AppendChar(C);
				}
			}
		}
		return Out + TEXT("\"");
	}

	bool RunPython(const FString& Statement)
	{
		if (!PythonReady())
		{
			return false;
		}
		FPythonCommandEx Command;
		Command.ExecutionMode = EPythonCommandExecutionMode::ExecuteStatement;
		Command.FileExecutionScope = EPythonFileExecutionScope::Public;
		Command.Command = Statement;
		const bool bOk = IPythonScriptPlugin::Get()->ExecPythonCommandEx(Command);
		if (!bOk)
		{
			UE_LOG(LogTirBridge, Warning, TEXT("python failed: %s"), *Command.CommandResult);
		}
		return bOk;
	}

	bool CallGlue(const FString& Function, const TArray<FString>& Args, bool bSaveAssets, TSharedPtr<FJsonObject>& OutResult,
		FString& OutError)
	{
		OutResult.Reset();
		if (!PythonReady())
		{
			OutError = TEXT("the editor's Python plugin is off");
			return false;
		}
		const FString Dir = FPaths::ConvertRelativePathToFull(FPaths::Combine(FPaths::ProjectSavedDir(), TEXT("TirBridge")));
		IFileManager::Get().MakeDirectory(*Dir, true);
		const FString OutPath = FPaths::Combine(Dir, FString::Printf(TEXT("glue-%s.json"), *Function));
		IFileManager::Get().Delete(*OutPath, false, true, true);
		FString Call = FString::Printf(TEXT("import tir_plugin_glue; tir_plugin_glue.%s(%s"), *Function, *PyQuote(OutPath));
		for (const FString& Arg : Args)
		{
			Call += TEXT(", ") + PyQuote(Arg);
		}
		Call += bSaveAssets ? TEXT(", True)") : TEXT(", False)");
		RunPython(Call);
		bool bMissing = false;
		OutResult = ReadJsonObject(OutPath, bMissing, OutError);
		if (!OutResult.IsValid())
		{
			if (bMissing)
			{
				OutError = FString::Printf(TEXT("tir_plugin_glue.%s wrote no result (see the Output Log)"), *Function);
			}
			return false;
		}
		FString GlueError;
		if (OutResult->TryGetStringField(TEXT("error"), GlueError))
		{
			OutError = GlueError;
		}
		return OutResult->GetBoolField(TEXT("ok"));
	}
}
