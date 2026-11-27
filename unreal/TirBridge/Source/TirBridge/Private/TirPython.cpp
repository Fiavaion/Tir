// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#include "TirPython.h"

#include "IPythonScriptPlugin.h"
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
}
