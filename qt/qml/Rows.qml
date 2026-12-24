// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick

// Rows one under the other. `tail` is the last one there is to see: the others
// draw a line under them.
Column {
    id: rows
    objectName: "rows"
    // By where they are: those of a Repeater are put in their order only after
    // they are told of.
    readonly property Item tail: {
        let lowest = null;
        for (let i = 0; i < visibleChildren.length; ++i)
            if (visibleChildren[i].height > 0 && (lowest === null || visibleChildren[i].y >= lowest.y))
                lowest = visibleChildren[i];
        return lowest;
    }
    width: parent ? parent.width : 0
}
