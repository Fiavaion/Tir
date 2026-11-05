// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
//
// The "Tír" tab: where the bridge folder is, how the last push went, every push and pull this session,
// Pull to Tír, and the switch to the Python bridge.
#pragma once

#include "CoreMinimal.h"
#include "Widgets/DeclarativeSyntaxSupport.h"
#include "Widgets/SCompoundWidget.h"
#include "Widgets/Views/SListView.h"

class FTirBridgeWatcher;
class ITableRow;
class STableViewBase;

class STirBridgePanel : public SCompoundWidget
{
public:
	SLATE_BEGIN_ARGS(STirBridgePanel) {}
	SLATE_END_ARGS()

	void Construct(const FArguments& InArgs, FTirBridgeWatcher& InWatcher);
	virtual ~STirBridgePanel() override;

private:
	void Refresh();
	TSharedRef<ITableRow> MakeRow(TSharedPtr<FString> Line, const TSharedRef<STableViewBase>& Owner);

	FTirBridgeWatcher* Watcher = nullptr;
	FDelegateHandle ChangedHandle;
	TArray<TSharedPtr<FString>> Lines;
	TSharedPtr<SListView<TSharedPtr<FString>>> List;
};
